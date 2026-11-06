use super::*;

impl FolderApp {
    pub(crate) fn show_media_row(
        &mut self,
        ui: &mut egui::Ui,
        context: &egui::Context,
        index: usize,
        name: String,
    ) {
        let item = &self.controller.model.items[index];
        let full_path = item.relative_path.display().to_string();
        let display_label = self
            .controller
            .model
            .tags
            .display_label(&item.relative_path)
            .map(str::to_owned);
        let display_name = display_label.as_deref().unwrap_or(&name);
        let hover_text = display_label.as_ref().map_or_else(
            || full_path.clone(),
            |label| format!("显示名称：{label}\n磁盘文件：{full_path}"),
        );
        let thumbnail_path = item.absolute_path.clone();
        let thumbnail_type = item.media_type;
        let duration_pending = self.controller.pending_probes.contains_key(&thumbnail_path);
        let duration_label = (thumbnail_type == folder::MediaType::Video).then(|| {
            format_thumbnail_duration(
                item.metadata
                    .as_ref()
                    .and_then(|data| data.duration_seconds),
            )
            .unwrap_or_else(|| if duration_pending { "…" } else { "--:--" }.to_string())
        });
        let fully_marked = self
            .controller
            .model
            .tags
            .marks
            .get(&item.relative_path)
            .is_some_and(|mark| !mark.category.is_empty());
        let media_label = format!(
            "{}  {}{}",
            status_icon(item.status),
            media_type_label(item.media_type),
            if fully_marked { "  • 已标记" } else { "" }
        );
        let selected = self.controller.model.selected == Some(index);
        let abnormal = item.status != folder::MediaStatus::Ready
            || item.probe_error.is_some()
            || (selected && self.controller.model.preview_error.is_some());
        let marked_video = item.media_type == folder::MediaType::Video && fully_marked;
        let color_frame = egui::Frame::NONE
            .inner_margin(egui::Margin::same(0))
            .fill(if abnormal {
                egui::Color32::from_rgb(255, 224, 224)
            } else {
                egui::Color32::TRANSPARENT
            })
            .stroke(if abnormal {
                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(238, 150, 150))
            } else if marked_video {
                egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(55, 175, 90))
            } else {
                egui::Stroke::NONE
            });
        let mut thumbnail_clicked = false;
        let response = color_frame
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let thumb_size = egui::vec2(112.0, 63.0);
                    let thumbnail_response = if let Some(texture) =
                        self.view.thumbnails.get(&thumbnail_path)
                    {
                        ui.add(
                            egui::Image::new(texture)
                                .fit_to_exact_size(thumb_size)
                                .sense(egui::Sense::click()),
                        )
                    } else {
                        let (rect, response) =
                            ui.allocate_exact_size(thumb_size, egui::Sense::click());
                        let fill = if self.controller.failed_thumbnails.contains(&thumbnail_path) {
                            egui::Color32::from_gray(52)
                        } else {
                            egui::Color32::from_gray(38)
                        };
                        ui.painter().rect_filled(rect, 2.0, fill);
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            if self.controller.failed_thumbnails.contains(&thumbnail_path) {
                                "无预览"
                            } else {
                                "生成中"
                            },
                            egui::FontId::proportional(11.0),
                            egui::Color32::LIGHT_GRAY,
                        );
                        response
                    };
                    thumbnail_clicked = thumbnail_response.clicked();
                    if let Some(duration) = &duration_label {
                        draw_thumbnail_duration(ui, thumbnail_response.rect, duration);
                        thumbnail_response.on_hover_text(if duration_pending {
                            "正在读取视频时长".to_string()
                        } else if duration == "--:--" {
                            "无法读取视频时长".to_string()
                        } else {
                            format!("视频时长：{duration}")
                        });
                    }
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.label(media_label);
                        let response = ui
                            .add_sized(
                                [
                                    ui.available_width(),
                                    if display_label.is_some() { 24.0 } else { 40.0 },
                                ],
                                egui::Button::new(display_name)
                                    .selected(selected)
                                    .truncate()
                                    .frame(false),
                            )
                            .on_hover_text(hover_text);
                        if display_label.is_some() {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!("源文件：{name}"))
                                        .small()
                                        .weak(),
                                )
                                .truncate(),
                            );
                        }
                        response
                    })
                    .inner
                })
                .inner
            })
            .inner;
        if response.rect.intersects(ui.clip_rect())
            && !self.view.thumbnails.contains_key(&thumbnail_path)
        {
            self.controller
                .request_thumbnail(thumbnail_path, thumbnail_type, &repaint(context));
        }
        if selected && self.controller.model.scroll_to_selected {
            ui.scroll_to_rect(response.rect, Some(egui::Align::Center));
            self.controller.selection_revealed(index);
        }
        if response.clicked() || thumbnail_clicked {
            self.controller.select_media(index, &repaint(context));
        }
    }
    pub(crate) fn show_media_tree(
        &mut self,
        ui: &mut egui::Ui,
        context: &egui::Context,
        tree: &MediaTree,
    ) {
        let searching = !self.controller.model.query.trim().is_empty()
            || !self.controller.model.tag_query.trim().is_empty()
            || !self.controller.model.date_from_query.trim().is_empty()
            || !self.controller.model.date_to_query.trim().is_empty();
        for directory in &tree.directories {
            let reveal = self.controller.model.scroll_to_selected
                && self
                    .controller
                    .model
                    .selected
                    .and_then(|index| self.controller.model.items.get(index))
                    .is_some_and(|item| item.relative_path.starts_with(&directory.path));
            egui::CollapsingHeader::new(format!(
                "{} ({})",
                directory.name,
                directory.children.file_count()
            ))
            .id_salt((
                "media-directory",
                &self.controller.model.project_root,
                &directory.path,
            ))
            .default_open(true)
            .open((searching || reveal).then_some(true))
            .show(ui, |ui| {
                self.show_media_tree(ui, context, &directory.children)
            });
        }
        for &index in &tree.files {
            let name = self.controller.model.items[index]
                .relative_path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            self.show_media_row(ui, context, index, name);
        }
    }
}
