//! Selected-media preview, timeline, details, and tag controls.
use super::*;

impl FolderApp {
    fn render_preview_audio(&mut self, ui: &mut egui::Ui) {
        let audio = self.controller.model.preview_audio;
        let mut muted = audio.muted;
        let mute = ui.checkbox(&mut muted, "预览静音");
        self.view.preview_audio_focused = mute.has_focus();
        if mute.changed()
            && let Err(error) = self.controller.toggle_preview_mute()
        {
            self.controller.model.message = error;
        }
        let mut volume = self
            .view
            .pending_volume
            .map_or(audio.volume.get(), |(value, _)| value);
        let slider = ui.add(
            egui::Slider::new(&mut volume, 0..=100)
                .suffix("%")
                .text("预览音量"),
        );
        self.view.preview_audio_focused |= slider.has_focus();
        if slider.changed() {
            let delay = std::time::Duration::from_millis(150);
            self.view.pending_volume = Some((volume, std::time::Instant::now() + delay));
            ui.ctx().request_repaint_after(delay);
        }
        if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
            self.commit_preview_volume();
        }
    }

    pub(super) fn commit_preview_volume(&mut self) {
        if let Some((volume, _)) = self.view.pending_volume.take()
            && volume != self.controller.model.preview_audio.volume.get()
            && let Err(error) = folder::appearance::VolumePercent::try_from(volume)
                .and_then(|value| self.controller.set_preview_volume(value))
        {
            self.controller.model.message = error;
        }
    }

    pub(crate) fn render_preview(&mut self, context: &egui::Context) {
        self.view.preview_audio_focused = false;
        egui::CentralPanel::default().show(context, |ui| {
            if self.controller.organization_running() {
                ui.disable();
            }
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.controller.model.preview_available_width = ui.available_width().min(960.0);
                    self.controller.update_buffered_ranges(&repaint(context));
                    if let Some(index) = self.controller.model.selected {
                        if let Some(item) = self.controller.model.items.get(index).cloned() {
                            ui.heading("预览区");
                            ui.add_space(12.0);
                            let preview_width = ui.available_width().min(960.0);
                            let texture = self
                                .view
                                .playback_texture
                                .as_ref()
                                .or(self.view.preview_texture.as_ref());
                            let aspect = texture.map_or(16.0 / 9.0, |texture| {
                                let size = texture.size();
                                size[0] as f32 / size[1].max(1) as f32
                            });
                            let image_width = preview_width.min(540.0 * aspect);
                            let preview_size = egui::vec2(image_width, image_width / aspect);
                            let sense = if item.media_type == folder::MediaType::Video {
                                egui::Sense::click()
                            } else {
                                egui::Sense::hover()
                            };
                            let (rect, preview_response) =
                                ui.allocate_exact_size(preview_size, sense);
                            let image_rect =
                                egui::Rect::from_center_size(rect.center(), preview_size);
                            if let Some(texture) = texture {
                                ui.painter().image(
                                    texture.id(),
                                    image_rect,
                                    egui::Rect::from_min_max(
                                        egui::Pos2::ZERO,
                                        egui::pos2(1.0, 1.0),
                                    ),
                                    egui::Color32::WHITE,
                                );
                            } else {
                                ui.painter()
                                    .rect_filled(rect, 4.0, egui::Color32::from_gray(24));
                                let detail =
                                    if let Some(error) = &self.controller.model.preview_error {
                                        error.as_str()
                                    } else if item.media_type == folder::MediaType::Video {
                                        if self.controller.model.is_playing {
                                            "正在启动播放…"
                                        } else if self.controller.proxy_cache.is_none() {
                                            "请先选择代理缓存位置"
                                        } else {
                                            "正在准备预览代理…"
                                        }
                                    } else {
                                        "当前素材暂无可用预览"
                                    };
                                ui.painter().text(
                                    rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    detail,
                                    egui::FontId::proportional(18.0),
                                    if self.controller.model.preview_error.is_some() {
                                        egui::Color32::LIGHT_RED
                                    } else {
                                        egui::Color32::GRAY
                                    },
                                );
                            }
                            if item.media_type == folder::MediaType::Video {
                                if preview_response.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if preview_response.clicked() {
                                    self.controller.toggle_playback(&item, &repaint(context));
                                }
                            }
                            if item.media_type == folder::MediaType::Video
                                && let Some(duration) = item
                                    .metadata
                                    .as_ref()
                                    .and_then(|data| data.duration_seconds)
                            {
                                let max_time = duration.max(0.0);
                                let (in_point, out_point) =
                                    if self.controller.model.split_source.as_ref()
                                        == Some(&item.absolute_path)
                                    {
                                        (
                                            self.controller.model.split_in,
                                            self.controller.model.split_out,
                                        )
                                    } else {
                                        (None, None)
                                    };
                                let mut preview_seconds = self.controller.model.preview_seconds;
                                let response = timeline::video_timeline(
                                    ui,
                                    &mut preview_seconds,
                                    max_time,
                                    in_point,
                                    out_point,
                                    &self.controller.model.buffered_ranges,
                                );
                                self.view.timeline_slider_id = Some(response.id);
                                let mut seek_changed = response.changed();
                                ui.horizontal(|ui| {
                                    ui.label("预览时间");
                                    let position = ui.add(
                                        egui::DragValue::new(&mut preview_seconds)
                                            .range(0.0..=max_time)
                                            .speed(0.01)
                                            .fixed_decimals(3)
                                            .suffix(" 秒"),
                                    );
                                    self.view.text_input_focused |= position.has_focus();
                                    seek_changed |= position.changed();
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.label(format!("总时长 {max_time:.3} 秒"));
                                        },
                                    );
                                });
                                let completed = buffered_seconds(
                                    &self.controller.model.buffered_ranges,
                                    Some(duration),
                                );
                                let percent = if max_time > 0.0 {
                                    (completed / max_time * 100.0).clamp(0.0, 100.0)
                                } else {
                                    0.0
                                };
                                ui.label(format!(
                                    "已代理 {completed:.1} / {max_time:.1} 秒 ({percent:.0}%)"
                                ))
                                .on_hover_text(
                                    self.controller.model.buffered_error.as_deref().unwrap_or(
                                        "蓝色底线表示已完成且与当前源文件和预览尺寸匹配的代理片段",
                                    ),
                                );
                                if seek_changed {
                                    self.controller
                                        .seek_preview(preview_seconds, &repaint(context));
                                }
                            }
                            if item.media_type == folder::MediaType::Video {
                                ui.horizontal_wrapped(|ui| {
                                    let label = if self.controller.model.is_playing {
                                        "暂停 (空格)"
                                    } else {
                                        "播放 (空格)"
                                    };
                                    if ui.button(label).clicked() {
                                        self.controller.toggle_playback(&item, &repaint(context));
                                    }
                                    self.render_preview_audio(ui);
                                    ui.label(format!(
                                        "分段代理 {}p · 24 fps",
                                        ProxySize::for_preview_width(
                                            self.controller.model.preview_available_width
                                        )
                                        .height
                                    ));
                                });
                                ui.horizontal_wrapped(|ui| {
                                    let ready = self.controller.selected_video_duration().is_some();
                                    if ui
                                        .add_enabled(
                                            ready,
                                            egui::Button::new("标记入点 (Ctrl/⌘ I)"),
                                        )
                                        .clicked()
                                    {
                                        self.controller.mark_video_range(true);
                                    }
                                    if ui
                                        .add_enabled(
                                            ready,
                                            egui::Button::new("标记出点 (Ctrl/⌘ O)"),
                                        )
                                        .clicked()
                                    {
                                        self.controller.mark_video_range(false);
                                    }
                                    ui.label(format!(
                                        "入点 {} → 出点 {}",
                                        self.controller
                                            .model
                                            .split_in
                                            .map(|v| format!("{v:.3}s"))
                                            .unwrap_or_else(|| "未标记".into()),
                                        self.controller
                                            .model
                                            .split_out
                                            .map(|v| format!("{v:.3}s"))
                                            .unwrap_or_else(|| "未标记".into())
                                    ));
                                    if let Some((start, end)) =
                                        self.controller.selected_video_range()
                                    {
                                        ui.label(format!("选中 {:.3} 秒", end - start));
                                    }
                                });
                                ui.horizontal_wrapped(|ui| {
                                    if ui
                                        .add_enabled(
                                            self.controller.model.split_in.is_some(),
                                            egui::Button::new("清除入点"),
                                        )
                                        .clicked()
                                    {
                                        self.controller.clear_video_range_mark(true);
                                    }
                                    if ui
                                        .add_enabled(
                                            self.controller.model.split_out.is_some(),
                                            egui::Button::new("清除出点"),
                                        )
                                        .clicked()
                                    {
                                        self.controller.clear_video_range_mark(false);
                                    }
                                    if ui
                                        .add_enabled(
                                            self.controller.model.split_in.is_some()
                                                || self.controller.model.split_out.is_some(),
                                            egui::Button::new("清除范围"),
                                        )
                                        .clicked()
                                    {
                                        self.controller.clear_video_range();
                                    }
                                });
                                if self
                                    .controller
                                    .model
                                    .split_in
                                    .zip(self.controller.model.split_out)
                                    .is_some_and(|(start, end)| start >= end)
                                {
                                    ui.colored_label(egui::Color32::LIGHT_RED, "出点必须晚于入点");
                                }
                                if ui
                                    .add_enabled(
                                        self.controller.selected_video_range().is_some()
                                            && self.controller.export_job.is_none(),
                                        egui::Button::new("导出选中范围…"),
                                    )
                                    .clicked()
                                {
                                    self.export_selected_range(context);
                                }
                            }
                            ui.add_space(14.0);
                            ui.heading("素材信息");
                            egui::Grid::new("media_details")
                                .num_columns(2)
                                .spacing([24.0, 8.0])
                                .show(ui, |ui| {
                                    ui.label("磁盘文件");
                                    ui.monospace(item.relative_path.display().to_string());
                                    ui.end_row();
                                    ui.label("显示名称");
                                    ui.label(
                                        self.controller
                                            .model
                                            .tags
                                            .display_label(&item.relative_path)
                                            .unwrap_or("未设置"),
                                    );
                                    ui.end_row();
                                    ui.label("类型");
                                    ui.label(media_type_label(item.media_type));
                                    ui.end_row();
                                    ui.label("大小");
                                    ui.label(human_size(item.size));
                                    ui.end_row();
                                    ui.label("状态");
                                    ui.colored_label(
                                        status_color(item.status),
                                        item.status.label(),
                                    );
                                    ui.end_row();
                                    if let Some(metadata) = &item.metadata {
                                        ui.label("时长");
                                        ui.label(
                                            metadata
                                                .duration_seconds
                                                .map(format_duration)
                                                .unwrap_or_else(|| "未知".to_string()),
                                        );
                                        ui.end_row();
                                        ui.label("分辨率");
                                        ui.label(match (metadata.width, metadata.height) {
                                            (Some(width), Some(height)) => {
                                                format!("{width} × {height}")
                                            }
                                            _ => "未知".to_string(),
                                        });
                                        ui.end_row();
                                        ui.label("视频编码");
                                        ui.label(metadata.video_codec.as_deref().unwrap_or("未知"));
                                        ui.end_row();
                                        ui.label("音频");
                                        ui.label(if metadata.has_audio {
                                            metadata.audio_codec.as_deref().unwrap_or("有音频")
                                        } else {
                                            "无音频"
                                        });
                                        ui.end_row();
                                        ui.label("拍摄时间（本地）");
                                        ui.label(metadata.capture_time.as_deref().map_or_else(
                                            || "未读取到".to_string(),
                                            |timestamp| {
                                                folder::file_ops::display_capture_time(timestamp)
                                                    .unwrap_or_else(|| {
                                                        format!("{timestamp}（原始值，无有效时区）")
                                                    })
                                            },
                                        ));
                                        ui.end_row();
                                    }
                                    if let Some(error) = &item.probe_error {
                                        ui.label("媒体分析");
                                        ui.colored_label(egui::Color32::LIGHT_RED, error);
                                        ui.end_row();
                                    }
                                });
                            if self
                                .controller
                                .model
                                .tags
                                .display_label(&item.relative_path)
                                .is_some()
                                && ui
                                    .button("清除显示名称")
                                    .on_hover_text("删除项目数据库中的名称映射，显示原文件名")
                                    .clicked()
                            {
                                self.controller.clear_display_label(&item.relative_path);
                            }
                            let has_automatic_date = item
                                .metadata
                                .as_ref()
                                .and_then(|metadata| metadata.capture_time.as_deref())
                                .and_then(folder::file_ops::media_date_from_capture_time)
                                .or_else(|| {
                                    item.modified
                                        .and_then(folder::file_ops::media_date_from_modified)
                                })
                                .is_some();
                            if !has_automatic_date {
                                ui.horizontal(|ui| {
                                    ui.label("手动日期");
                                    let response = ui.add(
                                        egui::TextEdit::singleline(
                                            &mut self.controller.model.manual_date_input,
                                        )
                                        .hint_text("YYYYMMDD"),
                                    );
                                    self.view.text_input_focused |= response.has_focus();
                                    if response.changed() {
                                        self.controller.save_manual_date(&item.relative_path);
                                    }
                                });
                                if !self.controller.model.manual_date_input.trim().is_empty()
                                    && !folder::file_ops::is_valid_manual_date(
                                        self.controller.model.manual_date_input.trim(),
                                    )
                                {
                                    ui.colored_label(
                                        egui::Color32::LIGHT_RED,
                                        "请输入有效的 YYYYMMDD 日期",
                                    );
                                }
                            }
                            ui.add_space(12.0);
                            ui.heading("分类与镜头标记");
                            let dimensions = self.controller.model.tags.dimensions.clone();
                            let mut active = self.active_dimension();
                            egui::ScrollArea::horizontal()
                                .id_salt("dimensions")
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        for dimension in &dimensions {
                                            ui.selectable_value(
                                                &mut active,
                                                dimension.id,
                                                &dimension.name,
                                            );
                                        }
                                    });
                                });
                            self.view.active_dimension = Some(active);
                            for dimension in dimensions.into_iter().filter(|d| d.id == active) {
                                let tree = dimension.id;
                                let title = dimension.name;
                                ui.horizontal(|ui| {
                                    ui.label(format!(
                                        "{title}：{}",
                                        self.controller
                                            .model
                                            .tags
                                            .path_label(&item.relative_path, tree)
                                    ));
                                    if ui.button("清除").clicked() {
                                        self.controller.clear_tag(&item.relative_path, tree);
                                    }
                                });
                                let mut rules: Vec<_> = self
                                    .controller
                                    .model
                                    .tags
                                    .rules
                                    .iter()
                                    .filter(|rule| rule.tree == tree)
                                    .cloned()
                                    .collect();
                                rules.sort_by_key(|rule| {
                                    (self.controller.tag_depth(rule.id), rule.order, rule.id)
                                });
                                ui.horizontal_wrapped(|ui| {
                                    for rule in rules {
                                        let label = format!(
                                            "{}{}{}",
                                            "  ".repeat(self.controller.tag_depth(rule.id)),
                                            rule.name,
                                            rule.shortcut
                                                .as_ref()
                                                .map(|key| format!(" [{key}]"))
                                                .unwrap_or_default()
                                        );
                                        if ui.button(label).clicked() {
                                            self.controller.apply_tag(&item.relative_path, rule.id);
                                        }
                                    }
                                });
                            }
                        }
                    } else {
                        ui.vertical_centered(|ui| {
                            ui.add_space(220.0);
                            ui.heading("Folder DIT");
                            ui.label("选择项目文件夹后，素材会显示在左侧列表");
                        });
                    }
                });
        });
    }
}
