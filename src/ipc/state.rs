use super::protocol::WireRule;
use super::*;
use base64::Engine;
use folder::idle_proxy::IdleProxyStatus;
use serde_json::{Value, json};

impl Session {
    pub(super) fn snapshot(&self) -> Value {
        let model = &self.controller.model;
        let visible = model.visible_media_indices();
        let source_tape = model.source_tape_for_visible(&visible);
        let mut filters = json!({ "advanced": model.advanced_filters, "query": model.query, "tagQuery": model.tag_query, "dateFrom": model.date_from_query, "dateTo": model.date_to_query });
        if let Some(expression) = &model.filter_expression {
            filters["expression"] = json!(expression);
        }
        let items: Vec<Value> = model.items.iter().enumerate().map(|(index, item)| {
            let duration = item.metadata.as_ref().and_then(|metadata| metadata.duration_seconds).filter(|seconds| seconds.is_finite() && *seconds >= 0.0 && *seconds < u64::MAX as f64);
            let duration_state = if duration.is_some() { "ready" } else if self.controller.pending_probes.contains_key(&item.absolute_path) { "loading" } else { "unavailable" };
            let timestamp = item.metadata.as_ref().and_then(|metadata| metadata.capture_time.as_deref());
            let capture_time = timestamp.map(|timestamp| folder::file_ops::display_capture_time(timestamp).unwrap_or_else(|| format!("{timestamp}（原始值，无有效时区）")));
            let automatic_date = timestamp.and_then(folder::file_ops::media_date_from_capture_time).or_else(|| item.modified.and_then(folder::file_ops::media_date_from_modified));
            let mark = model.tags.marks.get(&item.relative_path);
            json!({
                "index": index,
                "path": item.relative_path.to_string_lossy(),
                "pathComponents": item.relative_path.components().filter_map(|component| match component { std::path::Component::Normal(part) => Some(part.to_string_lossy()), _ => None }).collect::<Vec<_>>(),
                "name": item.absolute_path.file_name().unwrap_or_default().to_string_lossy(),
                "displayLabel": model.tags.display_label(&item.relative_path),
                "mediaType": match item.media_type { folder::MediaType::Video => "video", folder::MediaType::Image => "image", folder::MediaType::Unknown => "unknown" },
                "bytes": item.size,
                "width": item.metadata.as_ref().and_then(|metadata| metadata.width),
                "height": item.metadata.as_ref().and_then(|metadata| metadata.height),
                "videoCodec": item.metadata.as_ref().and_then(|metadata| metadata.video_codec.as_deref()),
                "frameRate": item.metadata.as_ref().and_then(|metadata| metadata.frame_rate).filter(|value| value.is_finite() && *value > 0.0),
                "audioCodec": item.metadata.as_ref().and_then(|metadata| metadata.audio_codec.as_deref()),
                "hasAudio": item.metadata.as_ref().map(|metadata| metadata.has_audio),
                "status": item.status.label(),
                "duration": duration,
                "durationState": duration_state,
                "captureTime": capture_time,
                "automaticDate": automatic_date,
                "manualDate": model.tags.manual_dates.get(&item.relative_path),
                "mediaId": model.tags.media_records.get(&item.relative_path).and_then(|r| r.id),
                "assignments": model.tags.dimensions.iter().map(|d| (d.id.key(), mark.map(|m| m.path(d.id)).unwrap_or(&[]))).collect::<std::collections::BTreeMap<_,_>>(),
                "category": mark.map(|mark| mark.category.as_slice()).unwrap_or(&[]),
                "shot": mark.map(|mark| mark.shot.as_slice()).unwrap_or(&[]),
                "error": item.probe_error,
            })
        }).collect();
        let proxy_status = if self.controller.selected_proxy_pending() {
            Some(
                match self.controller.selected_proxy.as_ref().unwrap().status() {
                    IdleProxyStatus::Preparing { chunk, .. } => {
                        format!("当前视频缓冲：第 {} 段", chunk + 1)
                    }
                    IdleProxyStatus::CacheFull => "当前视频缓冲：缓存已满".into(),
                    _ => "当前视频缓冲：等待预览".into(),
                },
            )
        } else {
            self.controller
                .idle_proxy
                .as_ref()
                .map(|worker| match worker.status() {
                    IdleProxyStatus::Waiting => "闲时代理：等待系统闲置".into(),
                    IdleProxyStatus::Preparing { file, chunk } => format!(
                        "闲时代理：{} · 第 {} 段",
                        file.file_name().unwrap_or_default().to_string_lossy(),
                        chunk + 1
                    ),
                    IdleProxyStatus::CacheFull => "闲时代理：缓存已满".into(),
                    IdleProxyStatus::Complete => "闲时代理：已完成".into(),
                    IdleProxyStatus::Error { message, .. } => format!("闲时代理：{message}"),
                })
        };
        json!({
            "previewAudio": model.preview_audio,
            "onboardingComplete": model.onboarding_complete,
            "appearance": { "mode": model.appearance_mode, "language": model.language, "fullscreen": model.fullscreen, "error": model.appearance_error },
            "rulesRevision": model.tags.rules_revision(),
            "mapRevision": model.map_revision.to_string(),
            "dimensions": model.tags.dimensions,
            "projectRoot": model.project_root.as_ref().map(|root| root.to_string_lossy()),
            "projectGeneration": self.generation,
            "items": items,
            "visibleIndices": visible,
            "selected": model.selected,
            "message": model.message,
            "scanning": model.scanning,
            "organizePlan": model.show_organize_plan.then(|| model.organize_plan.iter().map(|entry| {
                let root = model.project_root.as_deref();
                let source = root.and_then(|path| entry.source.strip_prefix(path).ok()).unwrap_or(&entry.source);
                let destination = root.and_then(|path| entry.destination.strip_prefix(path).ok()).unwrap_or(&entry.destination);
                json!({ "source": source.to_string_lossy(), "destination": destination.to_string_lossy(), "error": entry.state.as_ref().err() })
            }).collect::<Vec<_>>()),
            "exporting": self.controller.export_job.is_some(),
            "organizing": self.controller.organization_running(),
            "organizationReport": model.organization_report,
            "tagError": model.tag_load_error,
            "configError": model.config_error,
            "proxyLocationNeeded": model.show_proxy_location,
            "proxyStatus": proxy_status,
            "mediaTools": {
                "checking": model.media_tools_checking,
                "error": model.media_tools_error,
                "platform": std::env::consts::OS,
                "windowsBuild": model.windows_build,
                "packageManager": model.media_package_manager,
                "installCommand": folder::media_tools::install_command(model.media_package_manager, cfg!(target_arch = "aarch64")),
                "installStatus": model.install_status,
                "installLog": model.install_log,
            },
            "sourceTape": source_tape,
            "preferences": { "autoplay": model.preferences.autoplay, "playbackSpeed": model.preferences.playback_speed, "playbackMode": model.preferences.playback_mode, "fileView": model.preferences.file_view, "copyVerifyHash": model.preferences.copy_verify_hash, "idleRender": model.preferences.proxy.idle_render, "idleSeconds": model.preferences.proxy.idle_seconds, "hardwareDecode": model.preferences.video.decode == folder::preferences::AccelerationMode::Hardware, "hardwareDecodeAvailable": cfg!(any(target_os = "macos", target_os = "windows")), "video": model.preferences.video },
            "filterRevision": model.filter_revision(),
            "filters": filters,
            "preview": {
                "seconds": model.preview_seconds,
                "duration": model.selected_video_duration(),
                "playing": model.is_playing,
                "error": model.preview_error,
                "splitIn": model.split_in,
                "splitOut": model.split_out,
                "canExport": model.selected_video_range().is_some() && self.controller.export_job.is_none() && !self.controller.organization_running(),
                "bufferedRanges": model.buffered_ranges,
            },
            "rules": model.tags.rules.iter().map(WireRule::from).collect::<Vec<_>>(),
        })
    }
    pub(super) fn refresh_identity(&mut self) {
        let model = &mut self.controller.model;
        let scan_finished = self.was_scanning && !model.scanning;
        self.was_scanning = model.scanning;
        if scan_finished
            || self.thumbnail_generation != model.scan_generation
            || !self
                .image_paths
                .iter()
                .eq(model.items.iter().map(|item| &item.absolute_path))
        {
            self.generation = self.generation.wrapping_add(1);
            self.thumbnail_generation = model.scan_generation;
            self.image_paths = model
                .items
                .iter()
                .map(|item| item.absolute_path.clone())
                .collect();
            self.thumbnail_queue.clear();
            // Empty CPU images represent already delivered browser images. A
            // changed list invalidates that client's index cache as a whole.
            model.thumbnails.retain(|_, image| !image.rgba.is_empty());
        }
    }
    pub(super) fn current_preview_identity(&self) -> Option<(u64, usize)> {
        self.controller
            .model
            .selected
            .map(|index| (self.generation, index))
    }
    pub(super) fn send_images(&mut self, writer: &SyncSender<Vec<u8>>) -> Result<(), String> {
        if self.controller.model.scanning {
            return Ok(());
        }
        let identity = self.current_preview_identity();
        if identity != self.preview_identity {
            // Clear a previous frame even when revisiting the same index before
            // another source produced an image. Keep this pending on backpressure.
            if let Some((generation, index)) = identity
                && !send_image(writer, "preview", generation, index, None)?
            {
                return Ok(());
            }
            self.preview_identity = identity;
            self.preview_visible = false;
        }
        if let Some((generation, index)) = identity {
            let model = &mut self.controller.model;
            let image = model
                .playback_image
                .as_mut()
                .or(model.preview_image.as_mut());
            if let Some(image) = image {
                if !image.rgba.is_empty() {
                    let encoded = jpeg_data_url(image)?;
                    if send_image(writer, "preview", generation, index, Some(encoded))? {
                        image.rgba.clear();
                        image.rgba.shrink_to_fit();
                        self.preview_visible = true;
                    }
                }
            } else if self.preview_visible
                && send_image(writer, "preview", generation, index, None)?
            {
                self.preview_visible = false;
            }
        }
        let model = &mut self.controller.model;
        let mut sent = 0;
        for (path, image) in &mut model.thumbnails {
            if image.rgba.is_empty() {
                continue;
            }
            let Some(index) = model
                .items
                .iter()
                .position(|item| item.absolute_path == *path)
            else {
                image.rgba.clear();
                continue;
            };
            if send_image(
                writer,
                "thumbnail",
                self.generation,
                index,
                Some(jpeg_data_url(image)?),
            )? {
                image.rgba.clear();
                image.rgba.shrink_to_fit();
                sent += 1;
                if sent >= 4 {
                    break;
                }
            } else {
                break;
            }
        }
        Ok(())
    }
}
fn send_image(
    writer: &SyncSender<Vec<u8>>,
    target: &str,
    generation: u64,
    index: usize,
    data_url: Option<String>,
) -> Result<bool, String> {
    enqueue_optional(writer, serde_json::to_vec(&json!({ "event": "image", "target": target, "projectGeneration": generation, "index": index, "dataUrl": data_url })).map_err(|error| error.to_string())?)
}
fn jpeg_data_url(image: &crate::services::media::DecodedImage) -> Result<String, String> {
    let [width, height] = image.size;
    if width == 0
        || height == 0
        || width > 8192
        || height > 8192
        || width
            .checked_mul(height)
            .and_then(|pixels| pixels.checked_mul(4))
            != Some(image.rgba.len())
    {
        return Err("Invalid decoded image dimensions".into());
    }
    let rgb: Vec<u8> = image
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|pixel| pixel[..3].iter().copied())
        .collect();
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 80)
        .encode(
            &rgb,
            width as u32,
            height as u32,
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|error| error.to_string())?;
    Ok(format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}
