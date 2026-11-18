//! Media filters, display modes, and the browsable inventory.
use super::*;

impl FolderApp {
    pub(crate) fn render_sidebar(&mut self, context: &egui::Context) {
        egui::SidePanel::left("media_list")
            .resizable(true)
            .default_width(390.0)
            .show(context, |ui| {
                if self.controller.organization_running() {
                    ui.disable();
                }
                ui.horizontal(|ui| {
                    ui.heading("素材区");
                    let mut file_view = self.controller.model.preferences.file_view;
                    ui.selectable_value(&mut file_view, FileView::Tree, "目录树");
                    ui.selectable_value(&mut file_view, FileView::List, "列表");
                    if file_view != self.controller.model.preferences.file_view {
                        self.controller.set_file_view(file_view);
                    }
                });
                if self.controller.model.preferences.file_view == FileView::Tree
                    && let Some(root) = &self.controller.model.project_root
                {
                    ui.strong(root.file_name().unwrap_or_default().to_string_lossy());
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            self.controller.model.project_root.is_some()
                                && self.controller.model.selected.is_some(),
                            egui::Button::new("生成名称 (Ctrl/⌘ R)"),
                        )
                        .on_hover_text("生成显示名称并保存到项目数据库，原文件名不变")
                        .clicked()
                    {
                        self.controller.rename_selected();
                    }
                    let probe_in_progress = self.controller.model.items.iter().any(|item| {
                        item.media_type == folder::MediaType::Video
                            && item.metadata.is_none()
                            && self
                                .controller
                                .pending_probes
                                .contains_key(&item.absolute_path)
                            && self
                                .controller
                                .model
                                .tags
                                .marks
                                .get(&item.relative_path)
                                .is_some_and(|mark| !mark.category.is_empty())
                    });
                    if ui
                        .add_enabled(
                            self.controller.model.project_root.is_some()
                                && self.controller.model.tag_path.is_some()
                                && !self.controller.model.scanning
                                && !probe_in_progress,
                            egui::Button::new("批量生成名称"),
                        )
                        .on_hover_text(
                            "按当前标记生成所有已分类素材的显示名称，仅保存到项目数据库，原文件名不变",
                        )
                        .clicked()
                    {
                        self.controller.rename_all(&repaint(context));
                    }
                });
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            self.controller.model.project_root.is_some()
                                && self.controller.model.tag_path.is_some()
                                && !self.controller.model.scanning,
                            egui::Button::new("按分类整理媒体文件"),
                        )
                        .on_hover_text("预览按分类与镜头类别移动素材的计划，确认后才修改磁盘文件")
                        .clicked()
                    {
                        self.controller.prepare_organization();
                    }
                    if ui
                        .add_enabled(
                            self.controller.model.project_root.is_some()
                                && self.controller.model.selected.is_some(),
                            egui::Button::new("移入回收站 (Ctrl/⌘ D)"),
                        )
                        .clicked()
                    {
                        self.controller.delete_selected();
                    }
                });
                ui.add_space(6.0);
                self.view.text_input_focused |= ui
                    .add(
                        egui::TextEdit::singleline(&mut self.controller.model.query)
                            .hint_text("搜索文件名或显示名称"),
                    )
                    .has_focus();
                self.view.text_input_focused |= ui
                    .add(
                        egui::TextEdit::singleline(&mut self.controller.model.tag_query)
                            .hint_text("搜索已应用的分类或镜头标签"),
                    )
                    .has_focus();
                ui.horizontal(|ui| {
                    ui.label("日期");
                    self.view.text_input_focused |= ui
                        .add_sized(
                            [94.0, 24.0],
                            egui::TextEdit::singleline(&mut self.controller.model.date_from_query)
                                .hint_text("起始 YYYYMMDD"),
                        )
                        .has_focus();
                    ui.label("至");
                    self.view.text_input_focused |= ui
                        .add_sized(
                            [94.0, 24.0],
                            egui::TextEdit::singleline(&mut self.controller.model.date_to_query)
                                .hint_text("结束 YYYYMMDD"),
                        )
                        .has_focus();
                    if ui.small_button("清除").clicked() {
                        self.controller.model.query.clear();
                        self.controller.model.tag_query.clear();
                        self.controller.model.date_from_query.clear();
                        self.controller.model.date_to_query.clear();
                    }
                });
                let invalid_from = !self.controller.model.date_from_query.trim().is_empty()
                    && !folder::file_ops::is_valid_manual_date(
                        self.controller.model.date_from_query.trim(),
                    );
                let invalid_to = !self.controller.model.date_to_query.trim().is_empty()
                    && !folder::file_ops::is_valid_manual_date(
                        self.controller.model.date_to_query.trim(),
                    );
                if invalid_from || invalid_to {
                    ui.colored_label(egui::Color32::LIGHT_RED, "日期请使用有效的 YYYYMMDD 格式");
                } else if !self.controller.model.date_from_query.trim().is_empty()
                    && !self.controller.model.date_to_query.trim().is_empty()
                    && self.controller.model.date_from_query > self.controller.model.date_to_query
                {
                    ui.colored_label(egui::Color32::LIGHT_RED, "起始日期不能晚于结束日期");
                }
                ui.add_space(6.0);

                let visible_items: Vec<(usize, String)> = self
                    .controller
                    .model
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| self.controller.item_matches_search(item))
                    .map(|(index, item)| (index, item.relative_path.display().to_string()))
                    .collect();

                if visible_items.is_empty() {
                    ui.centered_and_justified(|ui| {
                        ui.label("暂无素材");
                    });
                } else {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        if self.controller.model.preferences.file_view == FileView::Tree {
                            let tree =
                                MediaTree::from_paths(visible_items.iter().map(|(index, _)| {
                                    (
                                        *index,
                                        self.controller.model.items[*index].relative_path.as_path(),
                                    )
                                }));
                            self.show_media_tree(ui, context, &tree);
                        } else {
                            for (index, name) in visible_items {
                                self.show_media_row(ui, context, index, name);
                            }
                        }
                    });
                }
            });
    }
}
