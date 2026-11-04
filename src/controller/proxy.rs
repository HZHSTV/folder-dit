use super::*;

impl Controller {
    pub(crate) fn stop_selected_proxy(&mut self) {
        if let Some(worker) = self.selected_proxy.take() {
            worker.stop();
        }
        self.selected_proxy_scope = None;
    }
    pub(crate) fn selected_proxy_pending(&self) -> bool {
        self.selected_proxy.as_ref().is_some_and(|worker| {
            matches!(
                worker.status(),
                IdleProxyStatus::Waiting
                    | IdleProxyStatus::Preparing { .. }
                    | IdleProxyStatus::CacheFull
            )
        })
    }
    pub(crate) fn playback_encoder_busy(&self) -> bool {
        self.playback.as_ref().is_some_and(|playback| {
            playback
                .control
                .encoder
                .try_lock()
                .map_or(true, |slot| slot.is_some())
        })
    }
    pub(crate) fn update_selected_proxy(&mut self, context: &Repaint) {
        if self.organization_running() {
            return;
        }
        let scope = self.selected_proxy_source().zip(self.proxy_cache.clone());
        let Some((source, cache)) = scope.filter(|(source, _)| {
            !self.model.scanning
                && !self.model.media_tools_checking
                && self.model.media_tools_error.is_none()
                && !self.model.show_proxy_location
                && self.model.config_error.is_none()
                && self.preview_change_at.is_none()
                && self.model.preview_path.as_ref() == Some(&source.source.path)
                && self.model.preview_proxy_size == Some(source.size)
                && (self.preview_request.is_some()
                    || self.playback.is_some()
                    || self.model.loaded_preview_seconds.is_some())
        }) else {
            self.stop_selected_proxy();
            return;
        };
        let scope_matches = self.selected_proxy_scope.as_ref().is_some_and(|scope| {
            scope.root == self.model.project_root
                && scope.scan_generation == self.model.scan_generation
                && scope.source == source
                && Arc::ptr_eq(&scope.cache, &cache)
        });
        if !scope_matches {
            self.stop_selected_proxy();
            let Ok((start_chunk, _)) = seek_frame(self.model.preview_seconds) else {
                return;
            };
            // Revoke the project worker before releasing selected-video work.
            // This path runs once per selection/seek/size, not per playhead frame.
            self.pause_idle_proxy();
            self.selected_proxy = Some(IdleProxyWorker::start_selected(
                source.source.path.clone(),
                start_chunk,
                Arc::clone(&cache),
                source.size,
            ));
            self.selected_proxy_scope = Some(SelectedProxyScope {
                root: self.model.project_root.clone(),
                scan_generation: self.model.scan_generation,
                source,
                cache,
                #[cfg(any(feature = "native-gui", test))]
                start_chunk,
            });
        }
        if self.selected_proxy_pending() {
            self.pause_idle_proxy();
        }
        if let Some(worker) = &self.selected_proxy {
            // Playback and pause do not themselves block buffering. Only the
            // foreground still request or an active playback encoder preempts it.
            worker.set_foreground_busy(
                self.preview_request.is_some()
                    || self.playback_encoder_busy()
                    || self.export_job.is_some(),
            );
            context.request_repaint_after(if self.selected_proxy_pending() {
                Duration::from_millis(100)
            } else {
                Duration::from_secs(1)
            });
        }
    }
    pub(crate) fn pause_idle_proxy(&self) {
        if let Some(worker) = &self.idle_proxy {
            worker.set_foreground_busy(true);
        }
    }
    pub(crate) fn stop_idle_proxy(&mut self) {
        if let Some(worker) = self.idle_proxy.take() {
            worker.stop();
        }
        self.idle_proxy_scope = None;
    }
    pub(crate) fn set_idle_proxy_enabled(&mut self, enabled: bool) {
        if self.organization_guard().is_err() {
            return;
        }
        let Some(root) = &self.model.project_root else {
            return;
        };
        let mut config = self.model.preferences.clone();
        config.proxy.idle_render = enabled;
        match config.save(root) {
            Ok(()) => {
                self.stop_idle_proxy();
                self.model.preferences = config;
            }
            Err(error) => self.model.message = format!("闲时代理设置保存失败：{error}"),
        }
    }
    pub(crate) fn set_hardware_decode_enabled(&mut self, enabled: bool) -> Result<(), String> {
        let mut video = self.model.preferences.video;
        video.decode = if enabled {
            folder::preferences::AccelerationMode::Hardware
        } else {
            folder::preferences::AccelerationMode::Software
        };
        self.set_video_acceleration(video)
    }
    pub(crate) fn set_idle_proxy_delay(&mut self, seconds: u64) -> Result<(), String> {
        self.organization_guard()?;
        folder::preferences::validate_idle_seconds(seconds)?;
        let root = self.model.project_root.as_ref().ok_or("尚未选择项目")?;
        let mut config = self.model.preferences.clone();
        config.proxy.idle_seconds = seconds;
        config.save(root)?;
        self.model.preferences = config;
        if let Some(worker) = &self.idle_proxy {
            worker.set_idle_seconds(seconds);
        }
        Ok(())
    }
    pub(crate) fn update_idle_proxy(&mut self, context: &Repaint) {
        if self.organization_running() {
            return;
        }
        if !self.model.preferences.proxy.idle_render
            || self.model.media_tools_checking
            || self.model.media_tools_error.is_some()
            || self.model.scanning
            || self.model.show_proxy_location
            || self.model.config_error.is_some()
        {
            self.stop_idle_proxy();
            return;
        }
        let (Some(root), Some(cache)) = (&self.model.project_root, &self.proxy_cache) else {
            self.stop_idle_proxy();
            return;
        };
        let size = ProxySize::for_preview_width(self.model.preview_available_width);
        let scope_matches = self.idle_proxy_scope.as_ref().is_some_and(|scope| {
            scope.root == *root
                && scope.scan_generation == self.model.scan_generation
                && Arc::ptr_eq(&scope.cache, cache)
                && scope.size == size
                && self
                    .model
                    .items
                    .iter()
                    .filter(|item| item.media_type == folder::MediaType::Video)
                    .map(|item| (&item.absolute_path, item.size, item.modified))
                    .eq(scope
                        .sources
                        .iter()
                        .map(|source| (&source.path, source.bytes, source.modified)))
        });
        if !scope_matches {
            let scope = IdleProxyScope {
                root: root.clone(),
                scan_generation: self.model.scan_generation,
                cache: Arc::clone(cache),
                size,
                sources: self
                    .model
                    .items
                    .iter()
                    .filter(|item| item.media_type == folder::MediaType::Video)
                    .map(ProxySource::from)
                    .collect(),
            };
            self.stop_idle_proxy();
            if scope.sources.is_empty() {
                return;
            }
            self.idle_proxy = Some(IdleProxyWorker::start_with_idle_seconds(
                scope
                    .sources
                    .iter()
                    .map(|source| source.path.clone())
                    .collect(),
                Arc::clone(&scope.cache),
                scope.size,
                self.model.preferences.proxy.idle_seconds,
            ));
            self.idle_proxy_scope = Some(scope);
        }
        if let Some(worker) = &self.idle_proxy {
            // A paused playback may still be finishing its current chunk.
            // Never wait for its process lock on the GUI thread.
            worker.set_foreground_busy(
                self.model.is_playing
                    || self.preview_request.is_some()
                    || self.model.autoplay_pending
                    || self.playback_encoder_busy()
                    || self.selected_proxy_pending()
                    || self.model.show_rules
                    || self.model.show_organize_plan
                    || self.export_job.is_some(),
            );
            context.request_repaint_after(Duration::from_secs(1));
        }
    }
    pub(crate) fn selected_proxy_source(&self) -> Option<BufferedProxySource> {
        self.model
            .selected
            .and_then(|index| self.model.items.get(index))
            .filter(|item| item.media_type == folder::MediaType::Video)
            .map(|item| BufferedProxySource {
                source: ProxySource::from(item),
                size: ProxySize::for_preview_width(self.model.preview_available_width),
            })
    }
    pub(crate) fn clear_buffered_ranges(&mut self) {
        self.buffered_generation = self.buffered_generation.wrapping_add(1);
        self.model.buffered_ranges.clear();
        self.model.buffered_source = None;
        self.buffered_cache = None;
        self.buffered_revision = None;
        self.buffered_request = None;
        self.model.buffered_error = None;
    }
    pub(crate) fn buffered_scope_matches(&self, source: &BufferedProxySource) -> bool {
        self.model.buffered_source.as_ref() == Some(source)
            && self.selected_proxy_source().as_ref() == Some(source)
            && self
                .buffered_cache
                .as_ref()
                .zip(self.proxy_cache.as_ref())
                .is_some_and(|(previous, current)| Arc::ptr_eq(previous, current))
    }
    pub(crate) fn update_buffered_ranges(&mut self, context: &Repaint) {
        if self.organization_running() {
            return;
        }
        let scope = self.selected_proxy_source().zip(self.proxy_cache.clone());
        let Some((source, cache)) = scope.filter(|_| !self.model.scanning) else {
            if self.model.buffered_source.is_some() {
                self.clear_buffered_ranges();
            }
            return;
        };
        if !self.buffered_scope_matches(&source) {
            self.clear_buffered_ranges();
            self.model.buffered_source = Some(source.clone());
            self.buffered_cache = Some(Arc::clone(&cache));
        }
        let revision = cache.revision();
        if self.buffered_request.is_some() || self.buffered_revision == Some(revision) {
            return;
        }
        let generation = self.buffered_generation;
        self.buffered_request = Some((generation, revision));
        let sender = self.worker_sender.clone();
        let context = context.clone();
        thread::spawn(move || {
            // Capture revision before the filesystem snapshot. A concurrent
            // publication or eviction then forces another refresh afterward.
            let result = cache.completed_ranges(&source.source.path, source.size);
            let _ = sender.send(WorkerResult::ProxyRanges(
                generation, source, revision, result,
            ));
            context.request_repaint();
        });
    }
}
