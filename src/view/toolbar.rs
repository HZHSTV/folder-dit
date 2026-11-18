//! Project controls and background-work status.
use super::*;

impl FolderApp {
    pub(crate) fn render_toolbar(&mut self, context: &egui::Context) {
        egui::TopBottomPanel::top("toolbar").show(context, |ui| {
            if self.controller.organization_running() {
                ui.disable();
            }
            ui.horizontal_wrapped(|ui| {
                ui.heading("Folder DIT");
                if ui.button("FFmpeg 工具").clicked() {
                    self.view.tools_open = true;
                }
                ui.separator();
                if ui.button("选择项目文件夹").clicked() {
                    self.choose_project_folder(context);
                }
                if ui
                    .add_enabled(
                        self.controller.model.project_root.is_some() && !self.controller.model.scanning,
                        egui::Button::new("刷新扫描"),
                    )
                    .clicked()
                {
                    self.controller.scan_current_project(&repaint(context));
                }
                let rules_button = ui
                    .add_enabled(
                        self.controller.model.project_root.is_some() && self.controller.model.tag_path.is_some(),
                        egui::Button::new("标签规则"),
                    )
                    .on_hover_text("请先打开项目文件夹");
                if rules_button.clicked() {
                    self.controller.model.show_rules = true;
                }
                if ui
                    .add_enabled(
                        self.controller.model.project_root.is_some() && self.controller.model.tag_path.is_some(),
                        egui::Button::new("导入项目数据库"),
                    )
                    .on_hover_text(
                        "用 LadybugDB 或旧版 SQLite 的维度、标签、素材标记和显示名称替换当前项目数据",
                    )
                    .clicked()
                {
                    self.import_tag_database();
                }
                if ui
                    .add_enabled(
                        self.controller.model.project_root.is_some() && self.controller.model.tag_path.is_some(),
                        egui::Button::new("导出项目数据库"),
                    )
                    .on_hover_text("导出标签、快捷键、素材标记和文件名与显示名称的映射")
                    .clicked()
                {
                    self.export_tag_database();
                }
                ui.separator();
                let mut autoplay = self.controller.model.preferences.autoplay;
                if ui
                    .add_enabled(
                        self.controller.model.project_root.is_some() && self.controller.model.config_error.is_none(),
                        egui::Checkbox::new(&mut autoplay, "自动播放视频"),
                    )
                    .on_hover_text(
                        "选择视频后自动播放；关闭后显示静态预览，点击播放开始。设置会保存在本机。",
                    )
                    .changed()
                {
                    self.controller.set_autoplay(autoplay);
                }
                if ui
                    .add_enabled(self.controller.model.project_root.is_some(), egui::Button::new("代理位置"))
                    .clicked()
                {
                    self.controller.open_proxy_location();
                }
                let mut idle_render = self.controller.model.preferences.proxy.idle_render;
                if ui
                    .add_enabled(
                        self.controller.model.project_root.is_some() && self.controller.model.config_error.is_none(),
                        egui::Checkbox::new(&mut idle_render, "闲时准备代理"),
                    )
                    .on_hover_text(format!("系统闲置 {} 秒后逐个准备项目视频；操作电脑或预览播放时暂停。设置保存在此项目。", self.controller.model.preferences.proxy.idle_seconds))
                    .changed()
                {
                    self.controller.set_idle_proxy_enabled(idle_render);
                }
                let mut idle_seconds = self.controller.model.preferences.proxy.idle_seconds;
                let delay = ui.add_enabled(
                    self.controller.model.project_root.is_some()
                        && self.controller.model.config_error.is_none(),
                    egui::DragValue::new(&mut idle_seconds)
                        .range(5..=3600)
                        .speed(1)
                        .suffix(" 秒")
                        .prefix("后台准备延迟：")
                        .update_while_editing(false),
                ).on_hover_text("输入完成后按 Enter 或离开输入框保存。关闭闲时准备时也可预先设置延迟。");
                self.view.text_input_focused = delay.has_focus();
                if idle_seconds != self.controller.model.preferences.proxy.idle_seconds
                    && let Err(error) = self.controller.set_idle_proxy_delay(idle_seconds) {
                        self.controller.model.message = error;
                    }
                ui.separator();
                let mut video = self.controller.model.preferences.video;
                ui.add_enabled_ui(
                    self.controller.model.project_root.is_some()
                        && self.controller.model.config_error.is_none()
                        && self.controller.export_job.is_none(),
                    |ui| {
                        for (id, label, mode) in [
                            ("video_decode", "视频解码", &mut video.decode),
                            ("video_encode", "视频编码", &mut video.encode),
                        ] {
                            let mode_label = if *mode == folder::preferences::AccelerationMode::Software {
                                "软件"
                            } else {
                                "硬件优先"
                            };
                            egui::ComboBox::from_id_salt(id)
                                .selected_text(format!("{label}：{mode_label}"))
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(mode, folder::preferences::AccelerationMode::Software, "软件");
                                    ui.selectable_value(mode, folder::preferences::AccelerationMode::Hardware, "硬件优先（不可用时回退软件）");
                                });
                        }
                    },
                );
                if video != self.controller.model.preferences.video
                    && let Err(error) = self.controller.set_video_acceleration(video) {
                        self.controller.model.message = error;
                    }
                ui.label("项目：");
                self.view.text_input_focused |= ui
                    .add_sized(
                        [360.0, 24.0],
                        egui::TextEdit::singleline(&mut self.controller.model.project_input)
                            .hint_text("尚未选择项目文件夹"),
                    )
                    .has_focus();
            });
        });
    }

    pub(crate) fn render_status(&mut self, context: &egui::Context) {
        egui::TopBottomPanel::bottom("status").show(context, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(&self.controller.model.message);
                if self.controller.organization_running() {
                    ui.spinner();
                    if ui.button("取消整理").clicked() {
                        self.controller.cancel_organization();
                    }
                }
                if let Some(job) = &self.controller.export_job {
                    ui.spinner();
                    if ui
                        .add_enabled(
                            !job.cancel.load(Ordering::Relaxed),
                            egui::Button::new("取消导出"),
                        )
                        .clicked()
                    {
                        self.controller.cancel_video_export();
                    }
                }
                if self.controller.selected_proxy_pending() {
                    ui.separator();
                    let status = match self.controller.selected_proxy.as_ref().unwrap().status() {
                        IdleProxyStatus::Preparing { chunk, .. } => {
                            format!("当前视频缓冲：第 {} 段", chunk + 1)
                        }
                        _ => "当前视频缓冲：等待预览".into(),
                    };
                    let start_chunk = self
                        .controller
                        .selected_proxy_scope
                        .as_ref()
                        .map_or(0, |scope| scope.start_chunk);
                    ui.label(status).on_hover_text(format!(
                        "从第 {} 段向后准备代理，暂停播放时仍会继续。",
                        start_chunk + 1
                    ));
                }
                if let Some(worker) = &self.controller.idle_proxy {
                    ui.separator();
                    let status = match worker.status() {
                        IdleProxyStatus::Waiting => "闲时代理：等待系统闲置".into(),
                        IdleProxyStatus::Preparing { file, chunk } => format!(
                            "闲时代理：{} · 第 {} 段",
                            file.file_name().unwrap_or_default().to_string_lossy(),
                            chunk + 1,
                        ),
                        IdleProxyStatus::CacheFull => "闲时代理：缓存已满".into(),
                        IdleProxyStatus::Complete => "闲时代理：已完成".into(),
                        IdleProxyStatus::Error { file, message } => format!(
                            "闲时代理：{} · {message}",
                            file.file_name().unwrap_or_default().to_string_lossy(),
                        ),
                    };
                    ui.label(status);
                }
                if let Some(root) = &self.controller.model.project_root {
                    ui.separator();
                    ui.label(format!("素材 {} 个", self.controller.model.items.len()));
                    ui.separator();
                    ui.monospace(root.display().to_string());
                }
            });
            if let Some(report) = &self.controller.model.organization_report {
                ui.collapsing("目录整理结果", |ui| {
                    ui.label(report);
                });
            }
        });
    }
}
