use super::*;

impl Controller {
    pub(crate) fn selected_video_duration(&self) -> Option<f64> {
        self.model.selected_video_duration()
    }
    pub(crate) fn mark_video_range(&mut self, mark_in: bool) {
        let Some(duration) = self.selected_video_duration() else {
            self.model.message = "请先选择已读取时长的视频".into();
            return;
        };
        let selected_path = &self.model.items[self.model.selected.unwrap()].absolute_path;
        if self.model.split_source.as_ref() != Some(selected_path) {
            self.model.split_in = None;
            self.model.split_out = None;
            self.model.split_source = Some(selected_path.clone());
        }
        let position = if self.model.preview_path.as_ref() == Some(selected_path) {
            self.model.preview_seconds.clamp(0.0, duration)
        } else {
            0.0
        };
        if mark_in {
            self.model.split_in = Some(position);
        } else {
            self.model.split_out = Some(position);
        }
        if let (Some(start), Some(end)) = (self.model.split_in, self.model.split_out)
            && start > end
        {
            std::mem::swap(&mut self.model.split_in, &mut self.model.split_out);
            self.model.message = format!("已自动交换入点和出点：{end:.3} → {start:.3} 秒");
            return;
        }
        self.model.message = format!(
            "已标记{}：{position:.3} 秒",
            if mark_in {
                "入点 (Ctrl/Command+I)"
            } else {
                "出点 (Ctrl/Command+O)"
            }
        );
    }
    pub(crate) fn selected_video_range(&self) -> Option<(f64, f64)> {
        self.model.selected_video_range()
    }
    pub(crate) fn export_selected_range(&mut self, destination: PathBuf, context: &Repaint) {
        if self.organization_guard().is_err() {
            return;
        }
        self.pause_idle_proxy();
        if let Some(worker) = &self.selected_proxy {
            worker.set_foreground_busy(true);
        }
        if self.export_job.is_some() {
            return;
        }
        let Some((start, end)) = self.selected_video_range() else {
            self.model.message = "请用 I / O 或标记按钮设置有效范围，出点必须晚于入点".into();
            return;
        };
        let source = self.model.items[self.model.selected.unwrap()]
            .absolute_path
            .clone();

        self.stop_playback();
        self.model.autoplay_pending = false;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let sender = self.worker_sender.clone();
        let context = context.clone();
        let video = self.model.preferences.video;
        let worker = thread::spawn(move || {
            let result = folder::video_export::export_video_range_with_preferences(
                &source,
                &destination,
                start,
                end,
                &worker_cancel,
                video,
            );
            let _ = sender.send(WorkerResult::VideoExport(destination, result));
            context.request_repaint();
        });
        self.export_job = Some(VideoExportJob { cancel, worker });
        self.model.message = format!("正在导出 {start:.3}–{end:.3} 秒，原视频保持不变…");
    }
    pub(crate) fn pause_selected_preview(&mut self) {
        // Initialize a freshly selected source before cancelling its pending autoplay.
        // The regular preview tick can then decode a still and buffer the same source.
        if let Some(item) = self
            .model
            .selected
            .and_then(|i| self.model.items.get(i))
            .cloned()
        {
            self.prepare_preview_source(&item);
        }
        self.pause_playback();
    }

    pub(crate) fn pause_playback(&mut self) {
        self.model.autoplay_pending = false;
        if self.model.is_playing {
            if let Some(playback) = &self.playback {
                playback.control.pause();
                while playback.receiver.try_recv().is_ok() {}
            }
            self.model.is_playing = false;
        }
    }

    pub(crate) fn toggle_playback(&mut self, item: &folder::MediaItem, context: &Repaint) {
        self.pause_idle_proxy();
        self.model.autoplay_pending = false;
        if self.model.is_playing {
            self.pause_playback();
        } else if let Some(playback) = &self.playback
            && !playback.control.completed.load(Ordering::Acquire)
            && !playback.control.stop.load(Ordering::Relaxed)
        {
            while playback.receiver.try_recv().is_ok() {}
            playback.control.resume();
            self.model.is_playing = true;
        } else {
            // EOF/error cleanup can retain the receiver after the worker stops.
            // Restart from the paused visible position instead of reviving its
            // terminal state and interpreting an old EOF as fresh tape progress.
            if let Some(playback) = self.playback.take() {
                playback.control.stop();
            }
            self.start_playback(
                item.absolute_path.clone(),
                item.metadata.as_ref().is_none_or(|data| data.has_audio),
                context,
            );
        }
        context.request_repaint();
    }
    pub(crate) fn step_video_frame(&mut self, forward: bool, context: &Repaint) {
        if self.model.is_playing {
            return;
        }
        if self.source_tape_active() {
            self.step_source_tape(forward, context);
            return;
        }
        let Some(duration) = self.selected_video_duration() else {
            return;
        };
        let Some(seconds) = stepped_preview_seconds(self.model.preview_seconds, duration, forward)
        else {
            return;
        };
        if seconds == self.model.preview_seconds {
            return;
        }
        self.stop_playback();
        self.model.preview_seconds = seconds;
        self.model.loaded_preview_seconds = None;
        self.preview_change_at = None;
        self.model.autoplay_pending = false;
        self.model.playback_image = None;
        context.request_repaint();
    }
    pub(crate) fn prepare_preview_source(&mut self, item: &folder::MediaItem) {
        let path = &item.absolute_path;
        if self.model.preview_path.as_ref() != Some(path) {
            self.stop_playback();
            self.model.preview_path = Some(path.clone());
            self.model.manual_date_input = self
                .model
                .tags
                .manual_dates
                .get(&item.relative_path)
                .cloned()
                .unwrap_or_default();
            self.model.preview_image = None;
            self.model.playback_image = None;
            self.preview_request = None;
            self.model.preview_error = None;
            self.model.preview_seconds = 0.0;
            self.model.split_in = None;
            self.model.split_out = None;
            self.model.split_source = None;
            self.model.loaded_preview_seconds = None;
            self.model.preview_proxy_size = None;
            self.preview_change_at = None;
            self.selected_at = Some(Instant::now());
            self.model.autoplay_pending =
                item.media_type == folder::MediaType::Video && self.model.preferences.autoplay;
        }
    }
    pub(crate) fn update_preview(&mut self, context: &Repaint) {
        if self.organization_running() {
            return;
        }
        let Some(item) = self
            .model
            .selected
            .and_then(|index| self.model.items.get(index))
            .cloned()
        else {
            self.stop_playback();
            self.model.preview_path = None;
            self.model.preview_image = None;
            self.model.preview_proxy_size = None;
            return;
        };
        let path = item.absolute_path.clone();
        self.prepare_preview_source(&item);
        if item.media_type == folder::MediaType::Video
            && (self.proxy_cache.is_none()
                || self.model.show_proxy_location
                || self.model.media_tools_checking
                || self.model.media_tools_error.is_some())
        {
            return;
        }
        let proxy_size = ProxySize::for_preview_width(self.model.preview_available_width);
        if item.media_type == folder::MediaType::Video {
            if self
                .model
                .preview_proxy_size
                .is_some_and(|previous| previous != proxy_size)
            {
                let resume_playback = self.model.is_playing;
                self.stop_playback();
                self.model.loaded_preview_seconds = None;
                self.model.preview_error = None;
                self.model.autoplay_pending |= resume_playback;
            }
            self.model.preview_proxy_size = Some(proxy_size);
        }
        if self.model.autoplay_pending && item.media_type == folder::MediaType::Video {
            self.model.autoplay_pending = false;
            self.start_playback(
                path.clone(),
                item.metadata.as_ref().is_none_or(|data| data.has_audio),
                context,
            );
        }
        if item.media_type == folder::MediaType::Video
            && !self.model.scanning
            && item.metadata.is_none()
            && item.probe_error.is_none()
            && self
                .selected_at
                .is_some_and(|at| at.elapsed() >= Duration::from_millis(200))
        {
            self.start_media_probes(vec![path.clone()], Vec::new(), context);
        }
        if item.media_type == folder::MediaType::Video
            && item.metadata.is_none()
            && item.probe_error.is_none()
            && self
                .selected_at
                .is_some_and(|at| at.elapsed() < Duration::from_millis(200))
        {
            context.request_repaint_after(Duration::from_millis(200));
        }
        if self.playback.is_some() || item.media_type == folder::MediaType::Unknown {
            return;
        }
        if let Some(changed_at) = self.preview_change_at {
            if changed_at.elapsed() < Duration::from_millis(150) {
                context.request_repaint_after(Duration::from_millis(150));
                return;
            }
            self.preview_change_at = None;
        }
        let position = if item.media_type == folder::MediaType::Video {
            (self.model.preview_seconds * 1000.0) as u64
        } else {
            0
        };
        if self.preview_request.as_ref() == Some(&(path.clone(), position))
            || self.model.loaded_preview_seconds == Some(position as f64 / 1000.0)
        {
            return;
        }
        if let Some(control) = self.preview_control.take() {
            control.stop();
        }
        self.stop_selected_proxy();
        let cache = self.proxy_cache.clone();
        self.pause_idle_proxy();
        let control = Arc::new(PlaybackControl::default());
        self.preview_control = Some(Arc::clone(&control));
        self.preview_generation = self.preview_generation.wrapping_add(1);
        let generation = self.preview_generation;
        self.preview_request = Some((path.clone(), position));
        self.model.preview_error = None;
        let sender = self.worker_sender.clone();
        let context = context.clone();
        thread::spawn(move || {
            let result = load_preview_image(
                &path,
                item.media_type,
                position as f64 / 1000.0,
                &control,
                cache.as_deref(),
                proxy_size,
            );
            if !control.stop.load(Ordering::Relaxed) {
                let _ = sender.send(WorkerResult::Preview(generation, path, position, result));
                context.request_repaint();
            }
        });
    }
    pub(crate) fn start_playback(&mut self, path: PathBuf, has_audio: bool, context: &Repaint) {
        if self.organization_guard().is_err() {
            return;
        }
        if self.model.media_tools_checking || self.model.media_tools_error.is_some() {
            self.model.message = "请先在 FFmpeg 工具中完成设置".into();
            return;
        }
        self.pause_idle_proxy();
        let Some(cache) = self.proxy_cache.clone() else {
            self.model.show_proxy_location = true;
            return;
        };
        let proxy_size = ProxySize::for_preview_width(self.model.preview_available_width);
        let position = (self.model.preview_seconds * 1000.0) as u64;
        let keep_preparation = self.preview_request.as_ref() == Some(&(path.clone(), position))
            && self.model.preview_proxy_size == Some(proxy_size)
            && self
                .preview_control
                .as_ref()
                .is_some_and(|control| !control.stop.load(Ordering::Relaxed));
        if keep_preparation {
            // The playback worker waits on the cache's chunk lock and reuses
            // this encode. Preserve its control and generation until completion
            // so later stop/seek/selection changes can still cancel it.
            if let Some(playback) = self.playback.take() {
                playback.control.stop();
            }
        } else {
            // Starting playback reuses the selected video's background fill.
            // Explicit seek/selection/stop paths still cancel both kinds of work.
            self.stop_foreground_playback();
        }
        self.model.preview_proxy_size = Some(proxy_size);
        self.model.preview_error = None;
        let control = Arc::new(PlaybackControl::default());
        control.set_audio_volume(self.model.preview_audio.effective_volume());
        let thread_control = Arc::clone(&control);
        let (sender, receiver) = mpsc::sync_channel(2);
        let offset_seconds = self.model.preview_seconds;
        let playback_speed = self.model.preferences.playback_speed;
        let worker_path = path.clone();
        let worker_context = context.clone();
        thread::spawn(move || {
            run_proxy_decoder(
                ProxyDecoderInput {
                    path: worker_path,
                    offset_seconds,
                    has_audio,
                    playback_speed,
                    proxy_size,
                    cache,
                },
                thread_control,
                sender,
                move || worker_context.request_repaint(),
            )
        });
        self.playback = Some(PlaybackState { control, receiver });
        self.model.is_playing = true;
    }
    pub(crate) fn stop_playback(&mut self) {
        self.stop_selected_proxy();
        self.stop_foreground_playback();
    }
    pub(crate) fn stop_foreground_playback(&mut self) {
        self.preview_generation = self.preview_generation.wrapping_add(1);
        if let Some(control) = self.preview_control.take() {
            control.stop();
        }
        self.preview_request = None;
        if let Some(playback) = self.playback.take() {
            playback.control.stop();
        }
        self.model.is_playing = false;
    }
    pub(crate) fn poll_playback(&mut self, context: &Repaint) {
        let Some(playback) = &self.playback else {
            return;
        };
        let was_playing = self.model.is_playing;
        let mut latest = None;
        let mut failed = false;
        let mut disconnected = false;
        loop {
            match playback.receiver.try_recv() {
                Ok(PlaybackEvent::Frame(frame)) if self.model.is_playing => latest = Some(frame),
                Ok(PlaybackEvent::Frame(_)) => {}
                Ok(PlaybackEvent::Error(error)) => {
                    failed = true;
                    self.model.preview_error = Some(error);
                    self.model.preview_image = None;
                    self.model.playback_image = None;
                    latest = None;
                    disconnected = true;
                }
                Ok(PlaybackEvent::Warning(message)) => self.model.message = message,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if let Some(frame) = latest {
            self.model.playback_image = Some(DecodedImage {
                size: [frame.size.width, frame.size.height],
                rgba: frame.rgba,
            });
            self.model.preview_seconds = frame.seconds;
        }
        if disconnected {
            let completed = playback.control.completed.load(Ordering::Acquire);
            self.playback = None;
            self.model.is_playing = false;
            self.model.loaded_preview_seconds =
                Some((self.model.preview_seconds * 1000.0) as u64 as f64 / 1000.0);
            if completed && was_playing && !failed {
                self.advance_source_tape(context);
            }
        }
    }
}
