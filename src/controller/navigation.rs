use super::*;

impl Controller {
    pub(crate) fn request_thumbnail(
        &mut self,
        path: PathBuf,
        media_type: folder::MediaType,
        repaint: &Repaint,
    ) {
        if self.model.thumbnails.contains_key(&path)
            || self.pending_thumbnails.contains(&path)
            || self.failed_thumbnails.contains(&path)
            || !self.pending_thumbnails.insert(path.clone())
        {
            return;
        }
        let sender = self.worker_sender.clone();
        let repaint = repaint.clone();
        let hardware_decode = self.model.preferences.proxy.hardware_decode;
        thread::spawn(move || {
            let result = load_thumbnail(&path, media_type, hardware_decode);
            let _ = sender.send(WorkerResult::Thumbnail(path, result));
            repaint.request_repaint();
        });
    }

    pub(crate) fn select_media(&mut self, index: usize, repaint: &Repaint) {
        if index < self.model.items.len() {
            self.model.selected = Some(index);
            repaint.request_repaint();
        }
    }

    pub(crate) fn selection_revealed(&mut self, index: usize) {
        if self.model.selected == Some(index) {
            self.model.scroll_to_selected = false;
        }
    }

    pub(crate) fn navigate_media(&mut self, forward: bool, repaint: &Repaint) {
        let matching = self
            .model
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| self.item_matches_search(item));
        let visible: Vec<usize> = if self.model.preferences.file_view == FileView::Tree {
            MediaTree::from_paths(
                matching.map(|(index, item)| (index, item.relative_path.as_path())),
            )
            .file_indices()
        } else {
            matching.map(|(index, _)| index).collect()
        };
        if visible.is_empty() {
            return;
        }
        let current = self
            .model
            .selected
            .and_then(|selected| visible.iter().position(|index| *index == selected));
        let position = if forward {
            current.map_or(0, |position| (position + 1) % visible.len())
        } else {
            current.map_or(visible.len() - 1, |position| {
                (position + visible.len() - 1) % visible.len()
            })
        };
        self.model.scroll_to_selected = true;
        self.select_media(visible[position], repaint);
    }

    pub(crate) fn selected_media_is_video(&self) -> bool {
        self.model
            .selected
            .and_then(|index| self.model.items.get(index))
            .is_some_and(|item| item.media_type == folder::MediaType::Video)
    }

    pub(crate) fn toggle_selected_playback(&mut self, repaint: &Repaint) {
        if let Some(item) = self
            .model
            .selected
            .and_then(|index| self.model.items.get(index))
            .filter(|item| item.media_type == folder::MediaType::Video)
            .cloned()
        {
            self.toggle_playback(&item, repaint);
        }
    }

    /// Video range commands take precedence over legacy tag shortcuts.
    pub(crate) fn apply_range_shortcut(&mut self, shortcut: &str) -> bool {
        if matches!(shortcut, "I" | "O") && self.selected_video_duration().is_some() {
            self.mark_video_range(shortcut == "I");
            true
        } else {
            false
        }
    }

    /// Apply a normalized shortcut after the view accepts its input/focus state.
    pub(crate) fn apply_shortcut(&mut self, shortcut: &str) -> bool {
        if self.apply_range_shortcut(shortcut) {
            return true;
        }
        match shortcut {
            "R" => {
                self.rename_selected();
                return true;
            }
            "D" => {
                self.delete_selected();
                return true;
            }
            _ => {}
        }
        let Some(id) = self.model.tags.shortcut_target(shortcut) else {
            return false;
        };
        if self.model.project_root.is_none() || self.model.tag_path.is_none() {
            self.model.message = "请先打开项目，再使用标记快捷键".into();
            return true;
        }
        let Some(path) = self
            .model
            .selected
            .and_then(|index| self.model.items.get(index))
            .map(|item| item.relative_path.clone())
        else {
            self.model.message = "请先选择一个素材，再使用标记快捷键".into();
            return true;
        };
        self.apply_tag(&path, id);
        true
    }
}
