//! Classification pane layout and focus belong to this window.
use super::*;
use std::path::Path;

impl FolderApp {
    fn open_dimensions(&self) -> impl Iterator<Item = TagTree> + '_ {
        self.controller
            .model
            .tags
            .dimensions
            .iter()
            .map(|d| d.id)
            .filter(|id| !self.view.hidden_dimensions.contains(id))
    }

    /// Begin with the first available pane on a new clip. After tagging,
    /// continue from the pane just edited, wrapping past already filled panes.
    fn next_unassigned_dimension(&self, path: &Path, after: Option<TagTree>) -> Option<TagTree> {
        let open: Vec<_> = self.open_dimensions().collect();
        let start = after
            .and_then(|id| open.iter().position(|tree| *tree == id))
            .map_or(0, |i| i + 1);
        let tags = &self.controller.model.tags;
        open.iter()
            .cycle()
            .skip(start)
            .take(open.len())
            .copied()
            .find(|tree| {
                tags.rules.iter().any(|rule| rule.tree == *tree)
                    && tags
                        .marks
                        .get(path)
                        .is_none_or(|mark| mark.path(*tree).is_empty())
            })
    }

    pub(super) fn sync_classification_selection(&mut self) {
        let model = &self.controller.model;
        let media = model
            .selected
            .and_then(|index| model.items.get(index))
            .map(|item| item.relative_path.as_path());
        let selection = media.map(|path| (model.scan_generation, path));
        let previous = self
            .view
            .classification_selection
            .as_ref()
            .map(|(generation, path)| (*generation, path.as_path()));
        if selection != previous {
            if previous.map(|v| v.0) != Some(model.scan_generation) {
                self.view.hidden_dimensions.clear();
            }
            self.view.last_label_shortcut = None;
            self.view.classification_selection =
                selection.map(|(generation, path)| (generation, path.to_owned()));
            self.view.active_dimension =
                media.and_then(|path| self.next_unassigned_dimension(path, None));
        }
        if !self
            .open_dimensions()
            .any(|id| Some(id) == self.view.active_dimension)
        {
            let first_open = self.open_dimensions().next();
            self.view.active_dimension = first_open;
        }
    }

    fn toggle_labels(&mut self, path: &Path, ids: &[u64], tree: TagTree) {
        self.view.active_dimension = Some(tree);
        if let Err(error) = self.controller.apply_tags(path, ids, true) {
            self.controller.model.message = error;
            return;
        }
        if self
            .controller
            .model
            .tags
            .marks
            .get(path)
            .is_some_and(|m| !m.path(tree).is_empty())
            && let Some(next) = self.next_unassigned_dimension(path, Some(tree))
        {
            self.view.active_dimension = Some(next);
        }
    }

    pub(super) fn toggle_label_shortcut(&mut self, shortcut: &str) -> bool {
        let origin = self
            .view
            .last_label_shortcut
            .take()
            .filter(|(last, _)| last == shortcut)
            .map(|(_, tree)| tree)
            .or(self.view.active_dimension);
        let Some(tree) = origin else { return false };
        let model = &self.controller.model;
        if model.tags.shortcut_target_in(tree, shortcut).is_none() {
            return false;
        }
        let Some(path) = model
            .selected
            .and_then(|i| model.items.get(i))
            .map(|item| item.relative_path.clone())
        else {
            return false;
        };
        let ids: Vec<_> = model
            .tags
            .rules
            .iter()
            .filter(|rule| {
                rule.shortcut.as_deref() == Some(shortcut)
                    && !self.view.hidden_dimensions.contains(&rule.tree)
            })
            .map(|rule| rule.id)
            .collect();
        self.toggle_labels(&path, &ids, tree);
        if self.view.active_dimension != Some(tree) {
            self.view.last_label_shortcut = Some((shortcut.to_string(), tree));
        }
        true
    }

    pub(super) fn render_classification(&mut self, ui: &mut egui::Ui, path: &Path) {
        self.sync_classification_selection();
        ui.heading("分类与镜头标记");
        let dimensions = self.controller.model.tags.dimensions.clone();
        ui.horizontal_wrapped(|ui| {
            for dimension in &dimensions {
                let mut open = !self.view.hidden_dimensions.contains(&dimension.id);
                let checkbox = ui.checkbox(&mut open, &dimension.name);
                if checkbox.has_focus() {
                    self.view.classification_focus = Some(checkbox.id);
                }
                if checkbox.changed() {
                    self.view.last_label_shortcut = None;
                    if open {
                        self.view.hidden_dimensions.remove(&dimension.id);
                        self.view.active_dimension = Some(dimension.id);
                    } else {
                        self.view.hidden_dimensions.insert(dimension.id);
                    }
                }
            }
        });
        self.sync_classification_selection();
        let panes: Vec<_> = dimensions
            .into_iter()
            .filter(|d| !self.view.hidden_dimensions.contains(&d.id))
            .collect();
        let width = (ui.available_width() / panes.len().max(1) as f32 - 24.0).clamp(150.0, 320.0);
        egui::ScrollArea::horizontal()
            .id_salt("classification-panes")
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    for dimension in panes {
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width(width);
                                self.render_dimension_pane(ui, path, &dimension);
                            });
                        });
                    }
                });
            });
    }

    fn render_dimension_pane(
        &mut self,
        ui: &mut egui::Ui,
        path: &Path,
        dimension: &folder::tagging::TagDimension,
    ) {
        let tree = dimension.id;
        let heading = ui
            .add(
                egui::Button::selectable(self.view.active_dimension == Some(tree), &dimension.name)
                    .truncate(),
            )
            .on_hover_text(&dimension.name);
        if heading.has_focus() {
            self.view.classification_focus = Some(heading.id);
        }
        if heading.clicked() {
            self.view.active_dimension = Some(tree);
            self.view.last_label_shortcut = None;
        }
        let tags = &self.controller.model.tags;
        let assigned = tags.path_label(path, tree);
        ui.add(egui::Label::new(&assigned).truncate())
            .on_hover_text(assigned);
        let selected = tags
            .marks
            .get(path)
            .and_then(|mark| mark.path(tree).last())
            .copied();
        let mut rules: Vec<_> = tags
            .rules
            .iter()
            .filter(|rule| rule.tree == tree)
            .cloned()
            .collect();
        rules.sort_by_key(|rule| (self.controller.tag_depth(rule.id), rule.order, rule.id));
        for rule in rules {
            let label = format!(
                "{}{}",
                "  ".repeat(self.controller.tag_depth(rule.id)),
                rule.name
            );
            let button = super::formatting::tag_choice(
                ui,
                selected == Some(rule.id),
                &label,
                rule.shortcut.as_deref(),
            );
            if button.has_focus() {
                self.view.classification_focus = Some(button.id);
            }
            if button.clicked() {
                self.view.last_label_shortcut = None;
                self.toggle_labels(path, &[rule.id], tree);
            }
        }
    }
}
