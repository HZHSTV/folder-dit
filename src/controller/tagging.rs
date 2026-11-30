use super::*;

impl Controller {
    pub(crate) fn save_dimension(
        &mut self,
        dimension: folder::tagging::TagDimension,
        expected_revision: &str,
    ) -> Result<(), String> {
        self.organization_guard()?;
        if expected_revision != self.model.tags.rules_revision() {
            return Err("标签规则已更新，请重新加载".into());
        }
        let mut next = self.model.tags.clone();
        next.upsert_dimension(dimension)?;
        if !self.commit_tags(next) {
            return Err(self.model.message.clone());
        }
        Ok(())
    }

    pub(crate) fn merge_duplicate_rules(&mut self, expected: &str) -> Result<(), String> {
        self.organization_guard()?;
        if expected != self.model.tags.rules_revision() {
            return Err("标签规则已更新，请重新查看后再合并".into());
        }
        let mut next = self.model.tags.clone();
        next.merge_duplicate_rules()?;
        if !self.commit_tags(next) {
            return Err(self.model.message.clone());
        }
        self.model.draft_rule = empty_rule(TagTree::Category, None);
        self.model.message = "重复标签已合并，子标签和素材标记已保留".into();
        Ok(())
    }

    pub(crate) fn load_tags(&mut self) {
        if self.organization_guard().is_err() {
            return;
        }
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
                self.model.message = "项目数据库已加载（.dit-folder/project.lbug）".into();
                self.model.tag_path = Some(path);
            }
            Err(error) => {
                self.model.tag_path = None;
                self.model.tags = TagStore::default();
                self.model.tag_load_error = Some(error.clone());
                self.model.message = format!("标签配置路径失败：{error}");
            }
        }
        self.model.invalidate_video_map();
    }
    pub(crate) fn commit_tags(&mut self, mut next: TagStore) -> bool {
        if self.organization_guard().is_err() {
            return false;
        }
        let Some(path) = &self.model.tag_path else {
            self.model.message = "请先选择项目文件夹，或修复无法读取的标签配置".into();
            return false;
        };
        match next.save_project_refresh(path) {
            Ok(()) => {
                self.model.tags = next;
                self.model.invalidate_video_map();
                self.model.message = "标签、标记与显示名称已保存".into();
                true
            }
            Err(error) => {
                self.model.message = format!("标签保存失败：{error}");
                false
            }
        }
    }
    #[cfg(feature = "native-gui")]
    pub(crate) fn item_matches_search(&self, item: &folder::MediaItem) -> bool {
        self.model.item_matches_search(item)
    }
    pub(crate) fn import_tag_database(&mut self, source: PathBuf) {
        if self.organization_guard().is_err() {
            return;
        }
        if self.model.tag_path.is_none() {
            self.model.message = "请先打开项目，再导入标签数据库".into();
            return;
        }

        match TagStore::load_project_readonly(&source) {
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
        if self.organization_guard().is_err() {
            return;
        }
        if self.model.tag_path.is_none() {
            self.model.message = "请先打开项目，再导出标签数据库".into();
            return;
        }

        match self.model.tags.export_project(&destination) {
            Ok(()) => self.model.message = format!("标签数据库已导出：{}", destination.display()),
            Err(error) => self.model.message = format!("导出失败：{error}"),
        }
    }
    pub(crate) fn apply_tags(
        &mut self,
        media: &std::path::Path,
        ids: &[u64],
        toggle: bool,
    ) -> Result<(), String> {
        if ids.is_empty() || ids.len() > 64 {
            return Err("标签数量无效".into());
        }
        let mut trees = std::collections::HashSet::new();
        let mut next = self.model.tags.clone();
        for id in ids {
            let rule = next
                .rules
                .iter()
                .find(|rule| rule.id == *id)
                .ok_or("标签不存在")?;
            if !trees.insert(rule.tree) {
                return Err("同一维度只能选择一个标签".into());
            }
            if toggle && next.marks.get(media).and_then(|m| m.path(rule.tree).last()) == Some(id) {
                next.clear(media, rule.tree);
            } else {
                next.apply(media, *id)?;
            }
        }
        if self.commit_tags(next) {
            Ok(())
        } else {
            Err(self.model.message.clone())
        }
    }
    pub(crate) fn reclassify_map_video(
        &mut self,
        index: usize,
        media_id: Option<i64>,
        assignments: &[(TagTree, Option<u64>)],
    ) -> Result<(), String> {
        let item = self
            .model
            .items
            .get(index)
            .filter(|item| item.media_type == folder::MediaType::Video)
            .ok_or("视频不存在")?;
        let tags = &self.model.tags;
        let path = &item.relative_path;
        if tags.media_records.get(path).and_then(|record| record.id) != media_id {
            return Err("视频地图已更新，请重新拖动".into());
        }
        if assignments.is_empty() || assignments.len() > tags.dimensions.len() {
            return Err("标记维度无效".into());
        }
        let mut dimensions = std::collections::HashSet::new();
        let mut next = tags.clone();
        let mut changed = false;
        for &(tree, endpoint) in assignments {
            if !dimensions.insert(tree) || !tags.dimensions.iter().any(|d| d.id == tree) {
                return Err("标记维度无效".into());
            }
            if endpoint.is_some_and(|id| !tags.rules.iter().any(|r| r.id == id && r.tree == tree)) {
                return Err("标签不属于该维度".into());
            }
            if tags
                .marks
                .get(path)
                .and_then(|mark| mark.path(tree).last())
                .copied()
                != endpoint
            {
                if let Some(id) = endpoint {
                    next.apply(path, id)?;
                } else {
                    next.clear(path, tree);
                }
                changed = true;
            }
        }
        if changed && !self.commit_tags(next) {
            return Err(self.model.message.clone());
        }
        Ok(())
    }
    pub(crate) fn generated_display_label(
        &self,
        item: &folder::MediaItem,
    ) -> Result<String, String> {
        self.model
            .generated_display_label(item, self.pending_probes.contains_key(&item.absolute_path))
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
                && self.pending_probes.contains_key(&item.absolute_path)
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
        if self.organization_guard().is_err() {
            return;
        }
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
        self.model.invalidate_video_map();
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
    #[cfg(feature = "native-gui")]
    pub(crate) fn tag_depth(&self, id: u64) -> usize {
        self.model.tag_depth(id)
    }
}
