use super::*;

impl Controller {
    pub(crate) fn load_tags(&mut self) {
        let Some(root) = &self.model.project_root else {
            return;
        };
        let result = (|| {
            if folder::project_storage::project_database_path(root).exists() {
                return folder::project_storage::open_project_database(root, None, None);
            }
            let registry_path = AppConfig::default_path()?;
            let mut registry = ProjectRegistry::load(registry_path.clone())?;
            let project = registry.register(root)?;
            let legacy_database = registry_path
                .parent()
                .unwrap()
                .join("projects")
                .join(project.id)
                .join("project.sqlite3");
            folder::project_storage::open_project_database(
                root,
                Some(&legacy_database),
                Some(&legacy_database.with_file_name("tags.tsv")),
            )
        })();
        match result {
            Ok((path, tags)) => {
                self.model.tags = tags;
                self.model.tag_load_error = None;
                self.model.message = "项目数据库已加载（.dit-folder/project.sqlite3）".into();
                self.model.tag_path = Some(path);
            }
            Err(error) => {
                self.model.tag_path = None;
                self.model.tags = TagStore::default();
                self.model.tag_load_error = Some(error.clone());
                self.model.message = format!("标签配置路径失败：{error}");
            }
        }
    }
    pub(crate) fn commit_tags(&mut self, mut next: TagStore) -> bool {
        let Some(path) = &self.model.tag_path else {
            self.model.message = "请先选择项目文件夹，或修复无法读取的标签配置".into();
            return false;
        };
        match next.save_sqlite_refresh(path) {
            Ok(()) => {
                self.model.tags = next;
                self.model.message = "标签、标记与显示名称已保存".into();
                true
            }
            Err(error) => {
                self.model.message = format!("标签保存失败：{error}");
                false
            }
        }
    }
    pub(crate) fn item_matches_search(&self, item: &folder::MediaItem) -> bool {
        self.model.item_matches_search(item)
    }
    pub(crate) fn import_tag_database(&mut self, source: PathBuf) {
        if self.model.tag_path.is_none() {
            self.model.message = "请先打开项目，再导入标签数据库".into();
            return;
        }

        match TagStore::load_sqlite_readonly(&source) {
            Ok(imported) => {
                if self.commit_tags(imported) {
                    self.model.draft_rule = empty_rule(TagTree::Category, None);
                    self.model.message = format!("已导入标签数据库：{}", source.display());
                }
            }
            Err(error) => self.model.message = format!("导入失败：{error}"),
        }
    }
    pub(crate) fn export_tag_database(&mut self, destination: PathBuf) {
        if self.model.tag_path.is_none() {
            self.model.message = "请先打开项目，再导出标签数据库".into();
            return;
        }

        match self.model.tags.save_sqlite(&destination) {
            Ok(()) => self.model.message = format!("标签数据库已导出：{}", destination.display()),
            Err(error) => self.model.message = format!("导出失败：{error}"),
        }
    }
    pub(crate) fn prepare_organization(&mut self) {
        let Some(root) = self.model.project_root.clone() else {
            self.model.message = "请先打开项目，再整理素材目录".into();
            return;
        };
        if self.model.tag_path.is_none() || self.model.scanning {
            self.model.message = "项目数据库不可用或正在扫描，请稍后重试".into();
            return;
        }
        let mut items = self.model.items.clone();
        items.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
        let mut reserved = HashSet::new();
        self.model.organize_plan.clear();
        for item in items {
            let mut folders = Vec::new();
            let mut categorized = false;
            if let Some(mark) = self.model.tags.marks.get(&item.relative_path) {
                if !mark.category.is_empty() {
                    categorized = true;
                    folders.extend(
                        self.model
                            .tags
                            .path_names(&mark.category)
                            .iter()
                            .map(|name| safe_filename_component(name)),
                    );
                    folders.extend(
                        self.model
                            .tags
                            .path_names(&mark.shot)
                            .iter()
                            .map(|name| safe_filename_component(name)),
                    );
                }
            }
            let mut requested = if categorized {
                root.clone()
            } else {
                item.absolute_path.parent().unwrap_or(&root).to_path_buf()
            };
            for folder in folders {
                requested.push(folder);
            }
            let filename = item
                .absolute_path
                .file_name()
                .map(PathBuf::from)
                .unwrap_or_default();
            requested.push(filename);
            let unchanged = requested == item.absolute_path;
            let mut destination = requested.clone();
            if !unchanged {
                let mut suffix = 1_u64;
                while destination.exists()
                    || reserved.contains(&destination.to_string_lossy().to_lowercase())
                {
                    let parent = requested.parent().unwrap_or(&root);
                    let stem = requested.file_stem().unwrap_or_default().to_string_lossy();
                    let extension = requested.extension().map(|value| value.to_string_lossy());
                    let name = extension.map_or_else(
                        || format!("{stem}_{suffix}"),
                        |extension| format!("{stem}_{suffix}.{extension}"),
                    );
                    destination = parent.join(name);
                    suffix += 1;
                }
            }
            reserved.insert(destination.to_string_lossy().to_lowercase());

            let state = if unchanged {
                Ok(())
            } else {
                validate_organization_paths(
                    &root,
                    &item.absolute_path,
                    &destination,
                    self.model
                        .preferences
                        .resolved_proxy_directory(&root)
                        .as_deref(),
                )
                .and_then(|()| {
                    let source_metadata = std::fs::metadata(&item.absolute_path)
                        .map_err(|error| format!("无法检查源素材：{error}"))?;
                    if source_metadata.len() != item.size
                        || item.modified.is_some_and(|modified| {
                            source_metadata.modified().ok() != Some(modified)
                        })
                    {
                        return Err("源素材已变化，请刷新项目后重新生成计划".into());
                    }
                    let mut writable_parent = destination.parent().unwrap_or(&root);
                    while !writable_parent.exists() {
                        if let Some(parent) = writable_parent.parent() {
                            writable_parent = parent;
                        } else {
                            break;
                        }
                    }
                    match std::fs::metadata(writable_parent) {
                        Ok(metadata) if metadata.permissions().readonly() => {
                            Err(format!("目标目录不可写：{}", writable_parent.display()))
                        }
                        Ok(_) => Ok(()),
                        Err(error) => Err(format!("无法检查目标目录权限：{error}")),
                    }
                })
            };
            self.model.organize_plan.push(OrganizeMove {
                source: item.absolute_path,
                destination,
                state,
            });
        }
        self.model.show_organize_plan = true;
    }
    pub(crate) fn execute_organization(&mut self, context: &Repaint) {
        let (Some(root), Some(database)) =
            (self.model.project_root.clone(), self.model.tag_path.clone())
        else {
            self.model.message = "请先打开项目，再整理素材目录".into();
            return;
        };
        if !self.model.show_organize_plan || self.model.scanning {
            self.model.message = "请先预览目录整理计划，并等待扫描完成".into();
            return;
        }
        let reviewed_plan = self.model.organize_plan.clone();
        self.prepare_organization();
        if self.model.organize_plan.len() != reviewed_plan.len()
            || self
                .model
                .organize_plan
                .iter()
                .zip(&reviewed_plan)
                .any(|(current, reviewed)| {
                    current.source != reviewed.source
                        || current.destination != reviewed.destination
                        || current.state.is_ok() != reviewed.state.is_ok()
                })
        {
            self.model.message = "项目文件或目录已变化，已重新生成计划，请再次检查后执行".into();
            return;
        }
        self.stop_idle_proxy();
        self.clear_buffered_ranges();
        self.stop_playback();
        self.model.preview_path = None;
        self.preview_request = None;
        self.model.preview_image = None;
        self.model.playback_image = None;
        let mut moved = 0_usize;
        let mut failed = 0_usize;
        let mut first_error = None;
        let copy_options = folder::file_ops::CopyOptions {
            verify_hash: self.model.preferences.copy_verify_hash,
        };
        for operation in reviewed_plan {
            let old_relative = operation
                .source
                .strip_prefix(&root)
                .unwrap_or(&operation.source)
                .to_path_buf();
            let new_relative = operation
                .destination
                .strip_prefix(&root)
                .unwrap_or(&operation.destination)
                .to_path_buf();
            if operation.source == operation.destination {
                continue;
            }
            let log_id = match TagStore::log_directory_operation(
                &database,
                &old_relative,
                &new_relative,
                "planned",
                operation.state.as_ref().err().map(String::as_str),
            ) {
                Ok(id) => id,
                Err(error) => {
                    failed += 1;
                    first_error.get_or_insert_with(|| {
                        format!(
                            "无法写入整理日志，已跳过 {}：{error}",
                            old_relative.display()
                        )
                    });
                    continue;
                }
            };
            if let Err(error) = operation.state {
                let _ =
                    TagStore::update_directory_operation(&database, log_id, "failed", Some(&error));
                first_error.get_or_insert_with(|| format!("{}：{error}", old_relative.display()));
                failed += 1;
                continue;
            }
            if let Some(parent) = operation.destination.parent()
                && let Err(error) = std::fs::create_dir_all(parent)
            {
                let _ = TagStore::update_directory_operation(
                    &database,
                    log_id,
                    "failed",
                    Some(&error.to_string()),
                );
                first_error.get_or_insert_with(|| format!("{}：{error}", old_relative.display()));
                failed += 1;
                continue;
            }
            if let Err(error) = folder::file_ops::move_file_without_overwrite_with_options(
                &operation.source,
                &operation.destination,
                copy_options,
            ) {
                let _ = TagStore::update_directory_operation(
                    &database,
                    log_id,
                    "failed",
                    Some(&error.to_string()),
                );
                first_error.get_or_insert_with(|| format!("{}：{error}", old_relative.display()));
                failed += 1;
                continue;
            }
            let mut next = self.model.tags.clone();
            next.relocate_media_record(&old_relative, new_relative);
            if !self.commit_tags(next) {
                match folder::file_ops::move_file_without_overwrite_with_options(
                    &operation.destination,
                    &operation.source,
                    copy_options,
                ) {
                    Ok(()) => {
                        first_error.get_or_insert_with(|| {
                            format!("{}：数据库保存失败，文件已回滚", old_relative.display())
                        });
                        let _ = TagStore::update_directory_operation(
                            &database,
                            log_id,
                            "failed",
                            Some("数据库保存失败，文件已回滚"),
                        );
                    }
                    Err(error) => {
                        let reason = format!("数据库保存失败，文件回滚失败：{error}");
                        first_error
                            .get_or_insert_with(|| format!("{}：{reason}", old_relative.display()));
                        let _ = TagStore::update_directory_operation(
                            &database,
                            log_id,
                            "failed",
                            Some(&reason),
                        );
                        self.model.message = reason;
                    }
                }
                failed += 1;
                continue;
            }
            if let Err(error) =
                TagStore::update_directory_operation(&database, log_id, "moved", None)
            {
                first_error.get_or_insert_with(|| {
                    format!(
                        "{}：素材已移动但整理日志更新失败：{error}",
                        old_relative.display()
                    )
                });
            }
            moved += 1;
        }
        self.model.organization_report = Some(format!(
            "目录整理完成：移动 {moved} 个，失败 {failed} 个，未移动项保留原位{}",
            first_error.map_or(String::new(), |error| format!("；首个问题：{error}"))
        ));
        self.scan_current_project(context);
    }
    pub(crate) fn apply_tag(&mut self, media: &std::path::Path, id: u64) {
        let mut next = self.model.tags.clone();
        match next.apply(media, id) {
            Ok(()) => {
                self.commit_tags(next);
            }
            Err(error) => self.model.message = error,
        }
    }
    pub(crate) fn generated_display_label(
        &self,
        item: &folder::MediaItem,
    ) -> Result<String, String> {
        self.model
            .generated_display_label(item, self.pending_probes.contains(&item.absolute_path))
    }
    pub(crate) fn rename_selected(&mut self) {
        let Some(index) = self.model.selected else {
            self.model.message = "请先选择一个素材，再按 R 生成显示名称".into();
            return;
        };
        if self.model.project_root.is_none() || self.model.tag_path.is_none() {
            self.model.message = "请先打开项目，再生成显示名称".into();
            return;
        }
        let Some(item) = self.model.items.get(index) else {
            self.model.message = "当前素材不存在，请刷新项目".into();
            return;
        };
        let label = match self.generated_display_label(item) {
            Ok(label) => label,
            Err(error) => {
                self.model.message = error;
                return;
            }
        };
        let mut next = self.model.tags.clone();
        next.display_labels
            .insert(item.relative_path.clone(), label.clone());
        if self.commit_tags(next) {
            self.model.message = format!("已保存显示名称：{label}（原文件名未改变）");
        }
    }
    pub(crate) fn rename_all(&mut self, context: &Repaint) {
        if self.model.project_root.is_none() || self.model.tag_path.is_none() {
            self.model.message = "请先打开项目，再批量生成显示名称".into();
            return;
        }
        let candidates: Vec<_> = self
            .model
            .items
            .iter()
            .filter(|item| {
                self.model
                    .tags
                    .marks
                    .get(&item.relative_path)
                    .is_some_and(|mark| !mark.category.is_empty())
            })
            .collect();
        if candidates.iter().any(|item| {
            item.media_type == folder::MediaType::Video
                && item.metadata.is_none()
                && self.pending_probes.contains(&item.absolute_path)
        }) {
            self.model.message = "正在读取已分类视频的拍摄时间，请稍后再批量生成显示名称".into();
            return;
        }
        let mut next = self.model.tags.clone();
        let mut saved = 0;
        let mut errors = Vec::new();
        for item in &candidates {
            match self.generated_display_label(item) {
                Ok(label) => {
                    next.display_labels
                        .insert(item.relative_path.clone(), label);
                    saved += 1;
                }
                Err(error) => errors.push(format!("{}：{error}", item.relative_path.display())),
            }
        }
        let unclassified = self.model.items.len().saturating_sub(candidates.len());
        // Publish all new mappings together; a failed save leaves every previous
        // label in memory and on disk intact. Playback and source paths stay valid.
        if saved > 0 && !self.commit_tags(next) {
            return;
        }
        self.model.message = format!(
            "显示名称已保存 {saved} 个，未完成 {} 个，未分类跳过 {unclassified} 个；原文件名未改变{}",
            errors.len(),
            errors
                .first()
                .map_or(String::new(), |error| format!("。{error}")),
        );
        context.request_repaint();
    }
    pub(crate) fn delete_selected(&mut self) {
        let Some(index) = self.model.selected else {
            self.model.message = "请先选择一个素材，再按 D 删除".into();
            return;
        };
        if self.model.project_root.is_none() || self.model.tag_path.is_none() {
            self.model.message = "请先打开项目，再删除素材".into();
            return;
        }
        let Some(item) = self.model.items.get(index).cloned() else {
            self.model.message = "当前素材不存在，请刷新项目".into();
            return;
        };
        self.stop_idle_proxy();
        self.clear_buffered_ranges();
        self.stop_playback();
        self.model.preview_path = None;
        self.model.preview_image = None;
        self.model.playback_image = None;
        if let Err(error) = folder::file_ops::move_to_trash(&item.absolute_path) {
            self.model.message = format!("删除失败，素材仍保留在原位置：{error}");
            return;
        }
        let mut next = self.model.tags.clone();
        next.forget_media(&item.relative_path);
        let saved = self.commit_tags(next);
        self.model.items.remove(index);
        self.model.selected = if self.model.items.is_empty() {
            None
        } else {
            Some(index.min(self.model.items.len() - 1))
        };
        self.stop_playback();
        self.model.preview_path = None;
        self.preview_request = None;
        self.model.preview_image = None;
        self.model.playback_image = None;
        self.selected_at = None;
        if saved {
            self.model.message = format!("已移入回收站：{}", item.relative_path.display());
        } else {
            self.model.message = format!(
                "素材已移入回收站，但数据库更新失败，旧记录保留：{}",
                item.relative_path.display()
            );
        }
    }
    pub(crate) fn tag_depth(&self, id: u64) -> usize {
        self.model.tag_depth(id)
    }
}

fn validate_organization_paths(
    root: &std::path::Path,
    source: &std::path::Path,
    destination: &std::path::Path,
    cache: Option<&std::path::Path>,
) -> Result<(), String> {
    let canonical_root = root
        .canonicalize()
        .map_err(|error| format!("无法检查项目目录：{error}"))?;
    let source_relative = source
        .strip_prefix(root)
        .map_err(|_| "源素材不在项目目录内")?;
    let destination_relative = destination
        .strip_prefix(root)
        .map_err(|_| "目标路径不在项目目录内")?;
    if source_relative == destination_relative {
        return Ok(());
    }
    let metadata =
        std::fs::symlink_metadata(source).map_err(|error| format!("源素材不可用：{error}"))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err("源素材不存在、不是普通文件或是符号链接".into());
    }
    let canonical_source = source
        .canonicalize()
        .map_err(|error| format!("无法检查源素材：{error}"))?;
    if !canonical_source.starts_with(&canonical_root) {
        return Err("源素材指向项目目录外".into());
    }
    if destination_relative
        .components()
        .next()
        .is_some_and(|component| {
            matches!(
                component.as_os_str().to_str(),
                Some(".dit-folder" | ".folder-dit-proxies")
            )
        })
        || cache.is_some_and(|cache| destination.starts_with(cache))
    {
        return Err("目标路径位于项目元数据或代理目录".into());
    }
    let mut existing_parent = destination.parent().ok_or("目标路径无父目录")?;
    while !existing_parent.exists() {
        existing_parent = existing_parent.parent().ok_or("无法检查目标路径")?;
    }
    let canonical_parent = existing_parent
        .canonicalize()
        .map_err(|error| format!("无法检查目标目录：{error}"))?;
    if !canonical_parent.starts_with(&canonical_root) {
        return Err("目标目录指向项目目录外".into());
    }
    Ok(())
}

#[cfg(test)]
mod organization_path_tests {
    use super::validate_organization_paths;
    use std::fs;

    #[test]
    fn organization_rejects_metadata_and_cache_destinations() {
        let root = std::env::temp_dir().join(format!(
            "folder-organize-paths-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let source = root.join("source.jpg");
        fs::write(&source, b"fixture").unwrap();
        let cache = root.join("custom-cache");
        for destination in [
            root.join(".dit-folder/source.jpg"),
            root.join(".folder-dit-proxies/source.jpg"),
            cache.join("source.jpg"),
        ] {
            assert!(
                validate_organization_paths(&root, &source, &destination, Some(&cache)).is_err()
            );
        }
        fs::remove_dir_all(root).unwrap();
    }
}
