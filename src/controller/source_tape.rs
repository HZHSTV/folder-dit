use super::*;
use folder::preferences::PlaybackMode;

impl Controller {
    pub(crate) fn source_tape_active(&self) -> bool {
        self.source_tape_supported
            && self.model.preferences.playback_mode == PlaybackMode::SourceTape
    }

    pub(crate) fn set_playback_mode(&mut self, mode: PlaybackMode) -> Result<(), String> {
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
            return Err("请等待导出完成或取消导出后再更改播放模式".into());
        }
        if mode == self.model.preferences.playback_mode {
            return Ok(());
        }
        let mut config = self.model.preferences.clone();
        config.playback_mode = mode;
        config.save(root)?;
        // The active source, source-time markers and playback state remain
        // unchanged. Only subsequent navigation/EOF behavior uses the new mode.
        self.model.preferences = config;
        Ok(())
    }

    pub(crate) fn seek_source_tape(
        &mut self,
        seconds: f64,
        revision: &str,
        repaint: &Repaint,
    ) -> Result<(), String> {
        self.organization_guard()?;
        if !self.source_tape_active() {
            return Err("请先切换到源磁带播放模式".into());
        }
        if self.model.scanning {
            return Err("正在扫描，请稍候".into());
        }
        let tape = self.model.source_tape();
        if revision != tape.revision {
            return Err("源磁带已更新，请等待界面刷新后重试".into());
        }
        let (index, local) = tape
            .locate(seconds)
            .ok_or("源磁带位置无效或没有可播放的视频")?;
        let resume = self.model.is_playing || self.model.autoplay_pending;
        self.seek_source_tape_target(index, local, resume, repaint)
    }

    fn seek_source_tape_target(
        &mut self,
        index: usize,
        seconds: f64,
        resume: bool,
        repaint: &Repaint,
    ) -> Result<(), String> {
        let item = self
            .model
            .items
            .get(index)
            .cloned()
            .ok_or("素材索引无效或正在扫描")?;
        self.stop_playback();
        self.select_media(index, repaint);
        self.prepare_preview_source(&item);
        self.model.scroll_to_selected = true;
        self.model.preview_seconds = seconds;
        self.model.loaded_preview_seconds = None;
        self.model.playback_image = None;
        self.model.preview_error = None;
        self.preview_change_at = None;
        // Explicit aggregate seeks must not pick up per-project autoplay merely
        // because they crossed a source boundary.
        self.model.autoplay_pending = resume;
        self.update_preview(repaint);
        repaint.request_repaint();
        Ok(())
    }

    pub(crate) fn step_source_tape(&mut self, forward: bool, repaint: &Repaint) {
        let Some(selected) = self.model.selected else {
            return;
        };
        let tape = self.model.source_tape();
        let Some((index, seconds)) = tape.step(selected, self.model.preview_seconds, forward)
        else {
            return;
        };
        if (index != selected || seconds != self.model.preview_seconds)
            && let Err(error) = self.seek_source_tape_target(index, seconds, false, repaint)
        {
            self.model.message = error;
        }
    }

    /// Handle Play when the current selection is outside the tape or the final
    /// source has naturally finished. Pausing and ordinary clip resumes fall
    /// through to the existing playback control.
    pub(crate) fn start_source_tape_if_needed(&mut self, repaint: &Repaint) -> bool {
        if !self.source_tape_active() || self.model.is_playing {
            return false;
        }
        let tape = self.model.source_tape();
        let current = tape
            .segments
            .iter()
            .position(|segment| Some(segment.index) == self.model.selected);
        let restart = current.is_none()
            || current.is_some_and(|position| {
                position + 1 == tape.segments.len()
                    && self.model.preview_seconds >= tape.segments[position].duration
            });
        if !restart {
            return false;
        }
        if let Some(first) = tape.segments.first() {
            if let Err(error) = self.seek_source_tape_target(first.index, 0.0, true, repaint) {
                self.model.message = error;
            }
        } else {
            self.model.message = "源磁带中没有可播放的视频".into();
        }
        true
    }

    pub(crate) fn advance_source_tape(&mut self, repaint: &Repaint) {
        if !self.source_tape_active() {
            return;
        }
        let Some(selected) = self.model.selected else {
            return;
        };
        if self
            .model
            .items
            .get(selected)
            .is_none_or(|item| self.model.preview_path.as_ref() != Some(&item.absolute_path))
        {
            return;
        }
        let tape = self.model.source_tape();
        let Some(position) = tape
            .segments
            .iter()
            .position(|segment| segment.index == selected)
        else {
            return;
        };
        if let Some(next) = tape.segments.get(position + 1) {
            if let Err(error) = self.seek_source_tape_target(next.index, 0.0, true, repaint) {
                self.model.message = error;
            }
        } else {
            // Retain the last delivered picture while the timeline reaches EOF.
            self.model.preview_seconds = tape.segments[position].duration;
            self.model.loaded_preview_seconds =
                Some((self.model.preview_seconds * 1000.0) as u64 as f64 / 1000.0);
            self.model.autoplay_pending = false;
            self.model.message = "源磁带播放完毕".into();
        }
    }
}
