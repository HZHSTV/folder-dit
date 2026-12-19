use super::protocol::{Command, MAX_SAFE_ID};
use super::*;
use std::path::{Path, PathBuf};

impl Session {
    fn require_project(&self) -> Result<(), String> {
        self.controller
            .model
            .project_root
            .as_ref()
            .map(|_| ())
            .ok_or_else(|| "请先选择项目文件夹".into())
    }
    fn require_settings(&self) -> Result<(), String> {
        self.require_project()?;
        if let Some(error) = &self.controller.model.config_error {
            return Err(format!("请先修复项目设置：{error}"));
        }
        Ok(())
    }
    fn require_tags(&self) -> Result<(), String> {
        self.require_project()?;
        if self.controller.model.tag_path.is_none() {
            return Err("项目数据库不可用，请先修复数据库".into());
        }
        if self.controller.model.scanning {
            return Err("正在扫描，请稍候".into());
        }
        Ok(())
    }
    fn selected_path(&self) -> Result<PathBuf, String> {
        if self.controller.model.scanning {
            return Err("正在扫描，请稍候".into());
        }
        self.controller
            .model
            .selected
            .and_then(|index| self.controller.model.items.get(index))
            .map(|item| item.relative_path.clone())
            .ok_or_else(|| "请先选择素材".into())
    }
    fn require_video(&self) -> Result<f64, String> {
        self.selected_path()?;
        self.controller
            .selected_video_duration()
            .ok_or_else(|| "请先选择已读取时长的视频".into())
    }
    pub(super) fn execute_guarded(
        &mut self,
        command: Command,
        expected_generation: Option<u64>,
        expected_selection: Option<protocol::SelectionGuard>,
        repaint: &Repaint,
    ) -> Result<Option<Vec<usize>>, String> {
        // Validate in the controller's serial dispatch, not against the host's
        // last published snapshot: another browser may have selected a source
        // while this request was queued or while its HTTP body was arriving.
        if let Some(expected) = expected_selection
            && (expected.index != self.controller.model.selected
                || expected.index.is_some_and(|index| {
                    index as u128 > MAX_SAFE_ID as u128
                        || index >= self.controller.model.items.len()
                }))
        {
            return Err("所选素材已改变，请等待界面刷新后重试".into());
        }
        self.execute_scoped(command, expected_generation, repaint)
    }
    pub(super) fn execute_scoped(
        &mut self,
        command: Command,
        expected_generation: Option<u64>,
        repaint: &Repaint,
    ) -> Result<Option<Vec<usize>>, String> {
        if !matches!(
            command,
            Command::Appearance { .. }
                | Command::FinishOnboarding
                | Command::Language { .. }
                | Command::FullscreenDefault { .. }
                | Command::TogglePreviewMute
                | Command::PreviewVolume { .. }
        ) && expected_generation
            .is_some_and(|expected| expected > MAX_SAFE_ID || expected != self.generation)
        {
            return Err("项目或素材列表已更新，请等待界面刷新后重试".into());
        }
        self.execute(command, repaint)
    }
    pub(super) fn execute(
        &mut self,
        command: Command,
        repaint: &Repaint,
    ) -> Result<Option<Vec<usize>>, String> {
        if self.controller.organization_running()
            && !matches!(
                &command,
                Command::Snapshot
                    | Command::SearchVideoMap { .. }
                    | Command::Shutdown
                    | Command::CancelOrganization
                    | Command::Appearance { .. }
                    | Command::FinishOnboarding
                    | Command::Language { .. }
                    | Command::FullscreenDefault { .. }
                    | Command::TogglePreviewMute
                    | Command::PreviewVolume { .. }
                    | Command::Dialog { .. }
                    | Command::CloseOrganization
                    | Command::Thumbnails { .. }
            )
        {
            return Err("正在整理媒体文件，请等待完成或取消整理".into());
        }
        if self.dialog_open
            && matches!(
                &command,
                Command::TogglePlayback
                    | Command::Step { .. }
                    | Command::Shortcut { .. }
                    | Command::Navigate { .. }
            )
        {
            return Err("请先关闭对话框".into());
        }
        match command {
            Command::CheckMediaTools => self.controller.check_media_tools(None, true, repaint)?,
            Command::InstallMediaTools { retry } => {
                self.controller.install_media_tools(retry, repaint)?
            }
            Command::MediaToolsLocation { path } => {
                self.controller
                    .check_media_tools(Some(PathBuf::from(path)), true, repaint)?
            }
            Command::Appearance { mode } => self.controller.set_appearance(mode)?,
            Command::FinishOnboarding => self.controller.finish_onboarding()?,
            Command::Language { language } => self.controller.set_language(language)?,
            Command::FullscreenDefault { enabled } => self.controller.set_fullscreen(enabled)?,
            Command::TogglePreviewMute => self.controller.toggle_preview_mute()?,
            Command::PreviewVolume { volume } => self.controller.set_preview_volume(volume)?,
            Command::MergeDuplicateRules { expected_revision } => {
                self.require_tags()?;
                self.controller.merge_duplicate_rules(&expected_revision)?;
            }
            Command::ImportPreset { path } => {
                self.require_tags()?;
                self.controller.import_preset(&absolute_path(&path)?)?;
            }
            Command::ExportPreset { path } => {
                self.require_tags()?;
                self.controller.export_preset(&new_destination(&path)?)?;
            }
            Command::OpenProject { path } => {
                let path = directory(&path)?;
                self.controller.open_project(path, repaint);
                self.thumbnail_queue.clear();
            }
            Command::Refresh => {
                self.require_project()?;
                if self.controller.model.scanning {
                    return Err("正在扫描，请稍候".into());
                }
                self.controller.scan_current_project(repaint);
            }
            Command::PrepareOrganization => {
                self.require_tags()?;
                self.controller.prepare_organization();
            }
            Command::ExecuteOrganization => {
                self.require_tags()?;
                if !self.controller.model.show_organize_plan {
                    return Err("请先预览目录整理计划".into());
                }
                self.controller.execute_organization(repaint)?;
            }
            Command::CancelOrganization => self.controller.cancel_organization(),
            Command::CloseOrganization => {
                self.controller.model.show_organize_plan = false;
                self.controller.model.organize_plan.clear();
            }
            Command::PausePreview => self.controller.pause_selected_preview(),
            Command::Select {
                index,
                preview_paused,
            } => {
                if self.controller.model.scanning || index >= self.controller.model.items.len() {
                    return Err("素材索引无效或正在扫描".into());
                }
                self.controller.select_media(index, repaint);
                if preview_paused {
                    self.controller.pause_selected_preview();
                }
                // Complete selection transition before a subsequent command can
                // mark or seek the old source.
                self.controller.update_preview(repaint);
            }
            Command::Navigate { forward } => {
                self.selected_path()?;
                self.controller.navigate_media(forward, repaint);
                self.controller.update_preview(repaint);
            }
            Command::SearchVideoMap {
                project_generation,
                map_revision,
                criteria,
                expression,
            } => {
                self.require_project()?;
                let model = &self.controller.model;
                if project_generation != self.generation
                    || map_revision != model.map_revision.to_string()
                {
                    return Err(crate::model::STALE_MAP_SEARCH.into());
                }
                criteria.validate_with_expression(expression.as_deref())?;
                let indices = model
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| item.media_type == folder::MediaType::Video)
                    .filter(|(_, item)| match &expression {
                        Some(expression) => expression.matches(item, &model.tags),
                        None => criteria.matches(item, &model.tags),
                    })
                    .map(|(index, _)| index)
                    .collect();
                return Ok(Some(indices));
            }
            Command::Filters {
                query,
                tag_query,
                expression,
                date_from,
                date_to,
                advanced,
                expected_revision,
            } => {
                self.controller.set_filters(
                    crate::model::FilterCriteria {
                        query,
                        tag_query,
                        date_from,
                        date_to,
                        advanced,
                    },
                    expression.map(|expression| *expression),
                    Some(&expected_revision),
                )?;
            }
            Command::Autoplay { enabled } => {
                self.require_settings()?;
                self.controller.set_autoplay(enabled);
            }
            Command::PlaybackMode { mode } => {
                self.require_settings()?;
                self.controller.set_playback_mode(mode)?;
            }
            Command::SourceTapeSeek { seconds, revision } => {
                self.require_project()?;
                self.controller
                    .seek_source_tape(seconds, &revision, repaint)?;
            }
            Command::PlaybackSpeed { speed } => {
                self.require_settings()?;
                self.controller.set_playback_speed(speed)?;
            }
            Command::FileView { value } => {
                self.require_settings()?;
                self.controller.set_file_view(value);
            }
            Command::CopyVerification { enabled } => {
                self.require_settings()?;
                self.controller.set_copy_verification(enabled)?;
            }
            Command::IdleRender { enabled } => {
                self.require_settings()?;
                self.controller.set_idle_proxy_enabled(enabled);
            }
            Command::IdleDelay { seconds } => {
                self.require_settings()?;
                self.controller.set_idle_proxy_delay(seconds)?;
            }
            Command::HardwareDecode { enabled } => {
                self.require_settings()?;
                self.controller.set_hardware_decode_enabled(enabled)?;
            }
            Command::VideoAcceleration { decode, encode } => {
                self.require_settings()?;
                self.controller
                    .set_video_acceleration(folder::preferences::VideoPreferences {
                        decode,
                        encode,
                    })?;
            }
            Command::PreviewWidth { width } => {
                if !width.is_finite() || !(160.0..=8192.0).contains(&width) {
                    return Err("预览宽度无效".into());
                }
                self.controller.model.preview_available_width = width;
            }
            Command::TogglePlayback => {
                if self.controller.model.preferences.playback_mode
                    == folder::preferences::PlaybackMode::SourceTape
                {
                    self.require_project()?;
                    if self.controller.model.scanning {
                        return Err("正在扫描，请稍候".into());
                    }
                    if !self.controller.model.is_playing
                        && self.controller.model.source_tape().segments.is_empty()
                    {
                        return Err("源磁带中没有可播放的视频".into());
                    }
                } else {
                    self.selected_path()?;
                    if !self.controller.selected_media_is_video() {
                        return Err("请选择视频".into());
                    }
                }
                self.controller.toggle_selected_playback(repaint);
            }
            Command::Seek { seconds } => {
                let duration = self.require_video()?;
                if !seconds.is_finite() || seconds < 0.0 || seconds > duration {
                    return Err("播放位置超出视频范围".into());
                }
                self.controller.seek_preview(seconds, repaint);
            }
            Command::Step { forward } => {
                self.require_video()?;
                self.controller.step_video_frame(forward, repaint);
            }
            Command::Mark { mark_in } => {
                self.require_video()?;
                self.controller.mark_video_range(mark_in);
            }
            Command::ClearMark { mark_in } => self.controller.clear_video_range_mark(mark_in),
            Command::ClearRange => self.controller.clear_video_range(),
            Command::CancelExport => self.controller.cancel_video_export(),
            Command::GenerateLabel => {
                self.require_tags()?;
                self.selected_path()?;
                self.controller.rename_selected();
            }
            Command::GenerateAllLabels => {
                self.require_tags()?;
                self.controller.rename_all(repaint);
            }
            Command::ClearLabel => {
                self.require_tags()?;
                let path = self.selected_path()?;
                self.controller.clear_display_label(&path);
            }
            Command::Trash => {
                self.require_tags()?;
                self.selected_path()?;
                self.controller.delete_selected();
                self.thumbnail_queue.clear();
            }
            Command::ApplyTag { id, toggle } => {
                self.require_tags()?;
                let path = self.selected_path()?;
                self.controller.apply_tags(&path, &[id], toggle)?;
            }
            Command::ApplyTags { ids, toggle } => {
                self.require_tags()?;
                let path = self.selected_path()?;
                self.controller.apply_tags(&path, &ids, toggle)?;
            }
            Command::ClearTag { tree } => {
                self.require_tags()?;
                let path = self.selected_path()?;
                self.controller.clear_tag(&path, tree.into());
            }
            Command::MapReclassify {
                index,
                media_id,
                project_generation,
                expected_revision,
                assignments,
            } => {
                self.require_tags()?;
                if project_generation != self.generation
                    || expected_revision != self.controller.model.map_revision.to_string()
                {
                    return Err("视频地图已更新，请重新拖动".into());
                }
                self.controller
                    .reclassify_map_video(index, media_id, &assignments)?;
            }
            Command::ManualDate { value } => {
                self.require_tags()?;
                if !value.is_empty() && !folder::file_ops::is_valid_manual_date(&value) {
                    return Err("请输入有效的 YYYYMMDD 日期".into());
                }
                let path = self.selected_path()?;
                self.controller.model.manual_date_input = value;
                self.controller.save_manual_date(&path);
            }
            Command::SaveDimension {
                id,
                name,
                order,
                expected_revision,
            } => {
                self.require_tags()?;
                self.controller.save_dimension(
                    folder::tagging::TagDimension {
                        id: id
                            .map(Into::into)
                            .unwrap_or(folder::tagging::TagTree::Dimension(0)),
                        name,
                        order,
                    },
                    &expected_revision,
                )?;
            }
            Command::SaveRule {
                rule,
                expected_revision,
            } => {
                self.require_tags()?;
                if expected_revision != self.controller.model.tags.rules_revision() {
                    return Err("标签规则已更新，请重新加载".into());
                }
                if rule.name.trim().len() > folder::tagging::MAX_TAG_NAME_BYTES {
                    return Err("标签名称不能超过 512 个 UTF-8 字节".into());
                }
                if rule.id > MAX_SAFE_ID
                    || rule.parent.is_some_and(|parent| parent > MAX_SAFE_ID)
                    || rule.shortcut.as_ref().is_some_and(|key| key.len() > 32)
                {
                    return Err("标签规则无效".into());
                }
                let mut rule: folder::tagging::TagRule = rule.into();
                rule.name = rule.name.trim().to_string();
                rule.shortcut = rule
                    .shortcut
                    .map(|key| key.trim().to_string())
                    .filter(|key| !key.is_empty());
                if rule
                    .shortcut
                    .as_deref()
                    .is_some_and(folder::tagging::is_reserved_shortcut)
                    && !self
                        .controller
                        .model
                        .tags
                        .rules
                        .iter()
                        .any(|old| old.id == rule.id && old.shortcut == rule.shortcut)
                {
                    return Err("Ctrl/Command+R/D/I/O 已用于应用操作".into());
                }
                let mut checked = self.controller.model.tags.clone();
                let id = checked.upsert(rule)?;
                if !self.controller.commit_tags(checked) {
                    return Err(self.controller.model.message.clone());
                }
                self.controller.model.draft_rule = self
                    .controller
                    .model
                    .tags
                    .rules
                    .iter()
                    .find(|rule| rule.id == id)
                    .unwrap()
                    .clone();
            }
            Command::DeleteRule {
                id,
                expected_revision,
            } => {
                self.require_tags()?;
                if expected_revision != self.controller.model.tags.rules_revision() {
                    return Err("标签规则已更新，请重新加载".into());
                }
                self.controller.model.draft_rule = self
                    .controller
                    .model
                    .tags
                    .rules
                    .iter()
                    .find(|rule| rule.id == id)
                    .cloned()
                    .ok_or("标签不存在")?;
                self.controller.delete_draft_rule();
            }
            Command::Shortcut { key, tree } => {
                let key = key.trim();
                folder::tagging::validate_shortcut(key)?;
                self.require_tags()?;
                self.selected_path()?;
                if let Some(tree) = tree {
                    if let Some(id) = self
                        .controller
                        .model
                        .tags
                        .shortcut_target_in(tree.into(), key)
                    {
                        let path = self.selected_path()?;
                        self.controller.apply_tags(&path, &[id], true)?;
                    }
                } else {
                    self.controller.apply_shortcut(key)?;
                }
            }
            Command::Thumbnails { indices } => {
                if indices.len() > 128
                    || indices
                        .iter()
                        .any(|index| *index >= self.controller.model.items.len())
                {
                    return Err("缩略图索引无效或批次过大".into());
                }
                if self.controller.model.scanning {
                    return Ok(None);
                }
                for index in indices {
                    // Valid indices and deduplication bound this queue by the
                    // loaded project. Keep every acknowledged request until
                    // the controller's bounded worker queue accepts it.
                    if !self.thumbnail_queue.contains(&index) {
                        self.thumbnail_queue.push_back(index);
                    }
                }
            }
            Command::Dialog { open } => {
                self.dialog_open = open;
                // Shared controller flag also suspends background project work.
                self.controller.model.show_rules = open;
                if open {
                    self.controller.pause_idle_proxy();
                }
            }
            Command::OpenProxyDialog => {
                self.require_project()?;
                self.controller.open_proxy_location();
            }
            Command::CloseProxyDialog => self.controller.close_proxy_location(),
            Command::ProxyLocation { path } => {
                self.require_settings()?;
                self.controller.set_proxy_location(directory(&path)?);
            }
            Command::ImportDatabase { path } => {
                self.require_tags()?;
                let path = absolute_path(&path)?;
                if !path.is_file() {
                    return Err("数据库文件不存在".into());
                }
                self.controller.import_tag_database(path);
            }
            Command::ExportDatabase { path } => {
                self.require_tags()?;
                self.controller.export_tag_database(new_destination(&path)?);
            }
            Command::ExportRange { path } => {
                self.require_video()?;
                if self.controller.export_job.is_some() {
                    return Err("已有视频正在导出".into());
                }
                if self.controller.selected_video_range().is_none() {
                    return Err("请先标记有效的入点和出点".into());
                }
                self.controller
                    .export_selected_range(new_destination(&path)?, repaint);
            }
            Command::Snapshot | Command::Shutdown => {}
        }
        Ok(None)
    }
}
fn absolute_path(value: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(value);
    if value.len() > 32_768
        || value.chars().any(|character| character.is_control())
        || !path.is_absolute()
    {
        return Err("路径无效，必须使用绝对路径".into());
    }
    Ok(path)
}
fn directory(value: &str) -> Result<PathBuf, String> {
    let path = absolute_path(value)?;
    if !path.is_dir() {
        return Err("目录不存在".into());
    }
    path.canonicalize().map_err(|error| error.to_string())
}
fn new_destination(value: &str) -> Result<PathBuf, String> {
    let path = absolute_path(value)?;
    if path.symlink_metadata().is_ok() {
        return Err("目标已存在，请选择新文件名".into());
    }
    if !path.parent().is_some_and(Path::is_dir) {
        return Err("目标文件夹不存在".into());
    }
    Ok(path)
}
