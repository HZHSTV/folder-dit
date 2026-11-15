use super::*;
use std::path::Path;

impl Controller {
    pub(crate) fn set_playback_speed(&mut self, speed: f64) -> Result<(), String> {
        self.organization_guard()?;
        let speed = folder::preferences::PlaybackSpeed::try_from(speed)?;
        let root = self
            .model
            .project_root
            .as_ref()
            .ok_or("请先选择项目文件夹")?;
        if self.model.config_error.is_some() {
            return Err("项目配置不可用，请先修复配置".into());
        }
        if self.export_job.is_some() {
            return Err("请等待导出完成或取消导出后再更改播放速度".into());
        }
        if speed == self.model.preferences.playback_speed {
            return Ok(());
        }
        let mut config = self.model.preferences.clone();
        config.playback_speed = speed;
        config.save(root)?;
        self.model.preferences = config;
        if self.playback.is_some() {
            // Restart video and original-source audio together at the displayed
            // source time. Cached chunks and selected-video buffering are reusable.
            let resume = self.model.is_playing;
            self.stop_foreground_playback();
            self.model.autoplay_pending = resume;
            self.model.loaded_preview_seconds = None;
        }
        self.model.message = format!("项目播放速度已设为 {} 倍", speed.multiplier());
        Ok(())
    }

    pub(crate) fn set_copy_verification(&mut self, enabled: bool) -> Result<(), String> {
        self.organization_guard()?;
        let root = self
            .model
            .project_root
            .as_ref()
            .ok_or("请先选择项目文件夹")?;
        if self.model.config_error.is_some() {
            return Err("项目配置不可用，请先修复配置".into());
        }
        let mut config = self.model.preferences.clone();
        config.copy_verify_hash = enabled;
        config.save(root)?;
        self.model.preferences = config;
        Ok(())
    }

    pub(crate) fn set_video_acceleration(
        &mut self,
        video: folder::preferences::VideoPreferences,
    ) -> Result<(), String> {
        self.organization_guard()?;
        let root = self
            .model
            .project_root
            .as_ref()
            .ok_or("请先选择项目文件夹")?;
        if self.model.config_error.is_some() {
            return Err("项目配置不可用，请先修复配置".into());
        }
        if self.export_job.is_some() {
            return Err("请等待导出完成或取消导出后再更改视频处理方式".into());
        }
        if video == self.model.preferences.video
            && self.model.preferences.proxy.hardware_decode
                == (video.decode == folder::preferences::AccelerationMode::Hardware)
        {
            return Ok(());
        }
        let mut config = self.model.preferences.clone();
        config.video = video;
        config.proxy.hardware_decode =
            video.decode == folder::preferences::AccelerationMode::Hardware;
        config.save(root)?;
        let cache = config
            .resolved_proxy_directory(root)
            .map(|directory| Arc::new(ProxyCache::with_video_preferences(directory, video)));
        let resume = self.model.is_playing;
        let decode_changed = video.decode != self.model.preferences.video.decode;
        self.stop_playback();
        self.stop_idle_proxy();
        self.clear_buffered_ranges();
        self.proxy_cache = cache;
        self.model.preferences = config;
        if decode_changed {
            self.restart_thumbnails_for_decode_change();
        }
        self.model.loaded_preview_seconds = None;
        self.model.preview_error = None;
        self.model.playback_image = None;
        self.model.autoplay_pending = resume;
        self.model.message = "视频处理设置已保存；硬件不可用时自动使用软件".into();
        Ok(())
    }

    pub(crate) fn set_autoplay(&mut self, enabled: bool) {
        if self.organization_guard().is_err() {
            return;
        }
        self.model.preferences.autoplay = enabled;
        self.model.autoplay_pending = false;
        if !enabled && self.model.is_playing {
            if let Some(playback) = &self.playback {
                playback.control.pause();
                while playback.receiver.try_recv().is_ok() {}
            }
            self.model.is_playing = false;
        }
        if let Some(root) = &self.model.project_root
            && let Err(error) = self.model.preferences.save(root)
        {
            self.model.message = format!("播放设置保存失败：{error}");
        }
    }

    pub(crate) fn set_file_view(&mut self, file_view: FileView) {
        if self.organization_guard().is_err() {
            return;
        }
        self.model.preferences.file_view = file_view;
        self.model.scroll_to_selected = true;
        if self.model.config_error.is_none()
            && let Some(root) = &self.model.project_root
            && let Err(error) = self.model.preferences.save(root)
        {
            self.model.message = format!("视图设置保存失败：{error}");
        }
    }

    pub(crate) fn open_proxy_location(&mut self) {
        if self.organization_guard().is_err() {
            return;
        }
        self.stop_playback();
        self.stop_idle_proxy();
        self.model.show_proxy_location = true;
    }

    pub(crate) fn close_proxy_location(&mut self) {
        self.model.show_proxy_location = false;
        self.model.loaded_preview_seconds = None;
    }

    pub(crate) fn cancel_video_export(&mut self) {
        if let Some(job) = &self.export_job {
            job.cancel.store(true, Ordering::Relaxed);
            self.model.message = "正在取消导出…".into();
        }
    }

    #[cfg(any(feature = "native-gui", test))]
    pub(crate) fn prepare_video_export(&mut self) -> Option<(PathBuf, f64, f64)> {
        if self.organization_guard().is_err() {
            return None;
        }
        self.pause_idle_proxy();
        if let Some(worker) = &self.selected_proxy {
            worker.set_foreground_busy(true);
        }
        if self.export_job.is_some() {
            return None;
        }
        let Some((start, end)) = self.selected_video_range() else {
            self.model.message = "请用 I / O 或标记按钮设置有效范围，出点必须晚于入点".into();
            return None;
        };
        let source = self.model.items[self.model.selected?].absolute_path.clone();
        Some((source, start, end))
    }

    pub(crate) fn seek_preview(&mut self, seconds: f64, repaint: &Repaint) {
        self.model.preview_seconds = seconds;
        self.model.loaded_preview_seconds = None;
        self.preview_change_at = Some(Instant::now());
        self.stop_playback();
        self.model.autoplay_pending = false;
        self.model.playback_image = None;
        repaint.request_repaint_after(Duration::from_millis(150));
    }

    pub(crate) fn clear_video_range_mark(&mut self, mark_in: bool) {
        if mark_in {
            self.model.split_in = None;
        } else {
            self.model.split_out = None;
        }
    }

    pub(crate) fn clear_video_range(&mut self) {
        self.model.split_in = None;
        self.model.split_out = None;
        self.model.split_source = None;
    }

    pub(crate) fn clear_display_label(&mut self, media: &Path) {
        let mut next = self.model.tags.clone();
        next.display_labels.remove(media);
        self.commit_tags(next);
    }

    pub(crate) fn save_manual_date(&mut self, media: &Path) {
        let value = self.model.manual_date_input.trim().to_string();
        let mut next = self.model.tags.clone();
        if value.is_empty() {
            next.manual_dates.remove(media);
        } else if folder::file_ops::is_valid_manual_date(&value) {
            next.manual_dates.insert(media.to_path_buf(), value);
        } else {
            return;
        }
        self.commit_tags(next);
    }

    pub(crate) fn clear_tag(&mut self, media: &Path, tree: TagTree) {
        let mut next = self.model.tags.clone();
        next.clear(media, tree);
        self.commit_tags(next);
    }

    #[cfg(any(feature = "native-gui", test))]
    pub(crate) fn save_draft_rule(&mut self) {
        let mut next = self.model.tags.clone();
        let mut draft = self.model.draft_rule.clone();
        draft.name = draft.name.trim().to_string();
        draft.shortcut = draft
            .shortcut
            .map(|key| key.trim().to_string())
            .filter(|key| !key.is_empty());
        let result = if draft
            .shortcut
            .as_deref()
            .is_some_and(folder::tagging::is_reserved_shortcut)
            && !self
                .model
                .tags
                .rules
                .iter()
                .any(|old| old.id == draft.id && old.shortcut == draft.shortcut)
        {
            Err("Ctrl/Command+R/D/I/O 已用于应用操作，请选择其他标签快捷键".into())
        } else {
            next.upsert(draft)
        };
        match result {
            Ok(id) => {
                if self.commit_tags(next) {
                    self.model.draft_rule = self
                        .model
                        .tags
                        .rules
                        .iter()
                        .find(|rule| rule.id == id)
                        .unwrap()
                        .clone();
                }
            }
            Err(error) => self.model.message = format!("规则未保存：{error}"),
        }
    }

    pub(crate) fn delete_draft_rule(&mut self) {
        let mut next = self.model.tags.clone();
        match next.delete(self.model.draft_rule.id) {
            Ok(()) => {
                if self.commit_tags(next) {
                    self.model.draft_rule = empty_rule(TagTree::Category, None);
                }
            }
            Err(error) => self.model.message = error,
        }
    }
}
