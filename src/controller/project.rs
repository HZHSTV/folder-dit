use super::*;

impl Controller {
    pub(crate) fn load_project_config(&mut self) {
        if self.organization_guard().is_err() {
            return;
        }
        self.stop_idle_proxy();
        self.clear_buffered_ranges();
        self.stop_playback();
        self.proxy_cache = None;
        self.model.show_proxy_location = true;
        self.model.config_error = None;
        let Some(root) = &self.model.project_root else {
            return;
        };
        match ProjectConfig::migrate_legacy(root) {
            Ok(config) => {
                self.proxy_cache = config.resolved_proxy_directory(root).map(|directory| {
                    Arc::new(ProxyCache::with_video_preferences(directory, config.video))
                });
                self.model.preferences = config;
                self.model.show_proxy_location = self.proxy_cache.is_none();
            }
            Err(error) => {
                self.model.preferences = ProjectConfig::default();
                self.model.message = format!("项目设置读取失败：{error}");
                self.model.config_error = Some(error);
            }
        }
    }
    pub(crate) fn set_proxy_location(&mut self, base: PathBuf) {
        if self.organization_guard().is_err() {
            return;
        }
        let Some(root) = self.model.project_root.clone() else {
            return;
        };
        if self.model.config_error.is_some() {
            return;
        }
        let result = (|| -> Result<(), String> {
            let canonical_root = root.canonicalize().map_err(|error| error.to_string())?;
            let canonical_base = base.canonicalize().map_err(|error| error.to_string())?;
            let directory = if canonical_base == canonical_root {
                canonical_root.join(".dit-folder/proxies")
            } else {
                canonical_base.join(".folder-dit-proxies")
            };
            std::fs::create_dir_all(&directory)
                .map_err(|error| format!("无法创建代理目录：{error}"))?;
            let mut config = self.model.preferences.clone();
            config.proxy.directory = Some(if canonical_base == canonical_root {
                PathBuf::from(".dit-folder/proxies")
            } else {
                directory.clone()
            });
            config.save(&root)?;
            self.stop_idle_proxy();
            self.clear_buffered_ranges();
            self.stop_playback();
            self.model.preferences = config;
            self.proxy_cache = Some(Arc::new(ProxyCache::with_video_preferences(
                directory,
                self.model.preferences.video,
            )));
            self.model.show_proxy_location = false;
            self.model.loaded_preview_seconds = None;
            self.model.autoplay_pending = self.model.preferences.autoplay
                && self
                    .model
                    .selected
                    .and_then(|index| self.model.items.get(index))
                    .is_some_and(|item| item.media_type == folder::MediaType::Video);
            self.model.message = "代理位置已保存到 .dit-folder/config.json".into();
            Ok(())
        })();
        if let Err(error) = result {
            self.model.message = error;
        }
    }
    pub(crate) fn open_project(&mut self, path: PathBuf, context: &Repaint) {
        if self.organization_guard().is_err() {
            return;
        }
        if let Err(error) = self.reset_filters_for_project(&path) {
            self.model.message = error;
            return;
        }
        self.model.organization_report = None;
        self.model.show_organize_plan = false;
        self.model.organize_plan.clear();
        self.pause_idle_proxy();

        self.stop_selected_proxy();
        self.stop_idle_proxy();
        self.clear_buffered_ranges();
        self.model.project_input = path.display().to_string();
        self.model.project_root = Some(path);
        self.model.selected = None;
        self.load_tags();
        self.load_project_config();
        self.register_project();
        self.scan_current_project(context);
    }
    pub(crate) fn register_project(&mut self) {
        if self.organization_guard().is_err() {
            return;
        }
        let Some(root) = &self.model.project_root else {
            return;
        };
        match AppConfig::default_path()
            .and_then(ProjectRegistry::load)
            .and_then(|mut registry| {
                registry.register(root)?;
                registry.save()
            }) {
            Ok(()) => self.model.message = "项目已注册".to_string(),
            Err(error) => self.model.message = format!("项目配置失败：{error}"),
        }
    }
    pub(crate) fn scan_current_project(&mut self, context: &Repaint) {
        if self.organization_guard().is_err() {
            return;
        }
        self.model.show_organize_plan = false;
        self.model.organize_plan.clear();
        let Some(root) = self.model.project_root.clone() else {
            self.model.message = "请先选择项目文件夹".to_string();
            return;
        };
        self.stop_selected_proxy();
        self.stop_idle_proxy();
        self.clear_buffered_ranges();
        self.model.scanning = true;
        self.model.scan_generation = self.model.scan_generation.wrapping_add(1);
        self.cancel_thumbnails();
        let generation = self.model.scan_generation;
        self.model.message = "正在扫描项目文件夹并读取文件指纹…".to_string();
        let sender = self.worker_sender.clone();
        let context = context.clone();
        thread::spawn(move || {
            let options = ScanOptions {
                probe_video: false,
                include_unknown: false,
                ..Default::default()
            };
            let result = MediaScanner::new(options).scan(&root).map(|report| {
                let identities = scan_media_identities(&report.items);
                (report, identities)
            });
            let _ = sender.send(WorkerResult::Scan(generation, root, result));
            context.request_repaint();
        });
    }
    pub(crate) fn poll_workers(&mut self, context: &Repaint) {
        while let Ok(result) = self.worker_receiver.try_recv() {
            match result {
                WorkerResult::MediaTools(refresh, result) => {
                    if let Some(job) = self.tools_job.take() {
                        let _ = job.worker.join();
                    }
                    self.model.media_tools_checking = false;
                    self.model.media_tools_error = result.err();
                    if refresh && self.model.media_tools_error.is_none() {
                        self.model.message = "FFmpeg、ffprobe、ffplay 已就绪".into();
                        if self.model.project_root.is_some() {
                            self.scan_current_project(context);
                        }
                    }
                }
                WorkerResult::Scan(generation, root, result)
                    if generation == self.model.scan_generation
                        && self.model.project_root.as_ref() == Some(&root) =>
                {
                    self.model.scanning = false;
                    match result {
                        Ok((report, identities)) => {
                            let mut next = self.model.tags.clone();
                            let identity_report =
                                reconcile_media_identities(&mut next, &identities);
                            let identity_saved = if self.model.tag_path.is_some() {
                                !identity_report.changed || self.commit_tags(next)
                            } else {
                                self.model.message = self
                                    .model
                                    .tag_load_error
                                    .clone()
                                    .unwrap_or_else(|| "项目数据库不可用".into());
                                false
                            };
                            let identity_error =
                                (!identity_saved).then(|| self.model.message.clone());
                            self.stop_playback();
                            self.model.items = report.items;
                            self.pending_probes.clear();
                            self.model.thumbnails.clear();
                            self.pending_thumbnails.clear();
                            self.failed_thumbnails.clear();
                            let probe_paths: Vec<PathBuf> = self
                                .model
                                .items
                                .iter()
                                .filter(|item| item.media_type == folder::MediaType::Video)
                                .map(|item| item.absolute_path.clone())
                                .collect();
                            let image_paths: Vec<PathBuf> = self
                                .model
                                .items
                                .iter()
                                .filter(|item| item.media_type == folder::MediaType::Image)
                                .map(|item| item.absolute_path.clone())
                                .collect();
                            self.pending_probes.extend(probe_paths.iter().cloned());
                            let sender = self.worker_sender.clone();
                            let context = context.clone();
                            thread::spawn(move || {
                                for path in probe_paths {
                                    let result = folder::probe_media(&path);
                                    if sender
                                        .send(WorkerResult::Probe(generation, path, result))
                                        .is_err()
                                    {
                                        break;
                                    }
                                    context.request_repaint();
                                }
                                for path in image_paths {
                                    let result = image::image_dimensions(&path)
                                        .map_err(|error| error.to_string());
                                    if sender
                                        .send(WorkerResult::ImageValidation(
                                            generation, path, result,
                                        ))
                                        .is_err()
                                    {
                                        break;
                                    }
                                    context.request_repaint();
                                }
                            });
                            self.model.selected = self.model.items.first().map(|_| 0);
                            self.model.preview_path = None;
                            self.preview_request = None;
                            self.model.preview_image = None;
                            self.model.playback_image = None;
                            self.model.preview_seconds = 0.0;
                            self.model.split_in = None;
                            self.model.split_out = None;
                            self.model.split_source = None;
                            self.selected_at = None;
                            self.model.message =
                                format!("扫描完成：{} 个素材", self.model.items.len());
                            if identity_report.relocated > 0 && identity_saved {
                                self.model.message.push_str(&format!(
                                    "；已识别 {} 个移动文件",
                                    identity_report.relocated
                                ));
                            }
                            if let Some(error) = identity_error {
                                self.model.message.push_str(&format!("；{error}"));
                            }
                            let warnings: Vec<_> = report
                                .warnings
                                .into_iter()
                                .chain(identity_report.messages)
                                .collect();
                            if let Some(first) = warnings.first() {
                                self.model.message.push_str(&format!(
                                    "；{} 条提示：{}",
                                    warnings.len(),
                                    first
                                ));
                            }
                        }
                        Err(error) => {
                            // Probes from the previous scan can no longer update
                            // this generation. Let retained items be retried.
                            self.pending_probes.clear();
                            self.model.message = format!("扫描失败：{error}");
                        }
                    }
                }
                WorkerResult::VideoExport(destination, result) => {
                    if let Some(job) = self.export_job.take() {
                        let _ = job.worker.join();
                    }
                    self.model.message = match result {
                        Ok(()) => {
                            format!("已导出选中范围：{}（原视频未修改）", destination.display())
                        }
                        Err(error) => format!("视频导出：{error}"),
                    };
                }
                WorkerResult::Probe(generation, path, result)
                    if generation == self.model.scan_generation =>
                {
                    self.pending_probes.remove(&path);
                    if let Some(item) = self
                        .model
                        .items
                        .iter_mut()
                        .find(|item| item.absolute_path == path)
                    {
                        match result {
                            Ok(metadata) => item.metadata = Some(metadata),
                            Err(error) => item.probe_error = Some(error.to_string()),
                        }
                    }
                }
                WorkerResult::ImageValidation(generation, path, result)
                    if generation == self.model.scan_generation =>
                {
                    if let Some(item) = self
                        .model
                        .items
                        .iter_mut()
                        .find(|item| item.absolute_path == path)
                    {
                        match result {
                            Ok((width, height)) => {
                                item.metadata = Some(folder::MediaMetadata {
                                    duration_seconds: None,
                                    frame_rate: None,
                                    width: Some(width),
                                    height: Some(height),
                                    video_codec: None,
                                    audio_codec: None,
                                    has_audio: false,
                                    capture_time: None,
                                });
                                item.probe_error = None;
                            }
                            Err(error) => {
                                item.probe_error = Some(format!("图片无法读取：{error}"));
                            }
                        }
                    }
                }
                WorkerResult::Preview(generation, path, position, result) => {
                    if generation == self.preview_generation
                        && self.preview_request.as_ref() == Some(&(path.clone(), position))
                    {
                        self.preview_request = None;
                        self.preview_control = None;
                        let current_position = (self.model.preview_seconds * 1000.0) as u64;
                        if !self.model.is_playing
                            && self.model.preview_path.as_ref() == Some(&path)
                            && current_position == position
                        {
                            let mut loaded_position = position;
                            match result {
                                Ok((image, actual_seconds)) => {
                                    self.model.preview_image = Some(image);
                                    self.model.playback_image = None;
                                    self.model.preview_error = None;
                                    if let Some(seconds) = actual_seconds {
                                        self.model.preview_seconds = seconds;
                                        loaded_position = (seconds * 1000.0) as u64;
                                    }
                                }
                                Err(error) => self.model.preview_error = Some(error),
                            }
                            self.model.loaded_preview_seconds =
                                Some(loaded_position as f64 / 1000.0);
                        }
                    }
                }
                WorkerResult::ProxyRanges(generation, source, revision, result)
                    if generation == self.buffered_generation
                        && self.buffered_request == Some((generation, revision))
                        && !self.model.scanning
                        && self.buffered_scope_matches(&source) =>
                {
                    self.buffered_request = None;
                    self.buffered_revision = Some(revision);
                    match result {
                        Ok(ranges) => {
                            self.model.buffered_ranges = ranges;
                            self.model.buffered_error = None;
                        }
                        Err(error) => {
                            self.model.buffered_ranges.clear();
                            self.model.buffered_error = Some(error);
                        }
                    }
                }
                _ => {}
            }
        }
        self.poll_organization(context);
        self.poll_thumbnails(context);
    }
}
