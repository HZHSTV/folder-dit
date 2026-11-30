use super::*;

impl FolderApp {
    pub(crate) fn media_tools_dialog(&mut self, context: &egui::Context) {
        if !self.view.tools_open
            && (self.view.tools_dismissed || self.controller.model.media_tools_error.is_none())
        {
            return;
        }
        let mut open = true;
        egui::Window::new("FFmpeg 视频工具").open(&mut open).show(context, |ui| {
            ui.label("视频需要 FFmpeg、ffprobe 和 ffplay；可选择已安装的 ffmpeg 文件。");
            if let Some(error) = &self.controller.model.media_tools_error { ui.label(error); }
            ui.add_enabled_ui(!self.controller.model.media_tools_checking && self.controller.export_job.is_none(), |ui| {
                if ui.button("选择 ffmpeg…").clicked() {
                    self.controller.stop_playback();
                    if let Some(path) = rfd::FileDialog::new().set_title("选择 ffmpeg（同目录需有 ffprobe 与 ffplay）").pick_file()
                        && let Err(error) = self.controller.check_media_tools(Some(path), true, &repaint(context)) { self.controller.model.message = error; }
                }
                if ui.button("重新检测").clicked()
                    && let Err(error) = self.controller.check_media_tools(None, true, &repaint(context)) { self.controller.model.message = error; }
            });
            if self.controller.model.media_tools_checking { ui.spinner(); }
            ui.label("尚未安装？Windows 可运行项目中的 scripts/install-ffmpeg.ps1，macOS 可运行 bash scripts/install-ffmpeg.sh。");
        });
        self.view.tools_open = open;
        if !open {
            self.view.tools_dismissed = true;
        }
    }

    pub(crate) fn show_tag_rules(&mut self, context: &egui::Context) {
        if !self.controller.model.show_rules {
            self.view.tag_merge_confirmation = None;
            self.view.dimension_edit = None;
            return;
        }
        if self.controller.model.project_root.is_none() || self.controller.model.tag_path.is_none()
        {
            self.controller.model.show_rules = false;
            self.view.tag_merge_confirmation = None;
            self.view.dimension_edit = None;
            self.controller.model.message = "请先打开项目，再创建或编辑标签规则".into();
            return;
        }
        if self
            .view
            .tag_merge_confirmation
            .as_ref()
            .is_some_and(|confirmation| {
                confirmation.generation != self.controller.model.scan_generation
            })
        {
            self.view.tag_merge_confirmation = None;
        }
        let mut open = self.controller.model.show_rules;
        if self
            .view
            .dimension_edit
            .as_ref()
            .is_some_and(|edit| edit.generation != self.controller.model.scan_generation)
        {
            self.view.dimension_edit = None;
        }
        egui::Window::new("标签规则与快捷键")
            .open(&mut open)
            .default_size([900.0, 640.0])
            .resizable(true)
            .show(context, |ui| {
                if self.view.tag_merge_confirmation.is_some() { ui.disable(); }
                ui.label("每个维度使用独立标签树，可新增或重命名维度。选择左侧标签可编辑；新增根标签或子标签后，在右侧填写并保存。");
                ui.label("标签快捷键支持 A–Z、0–9 和修饰键组合，可在不同维度重复使用。Ctrl/Command+R/D/I/O 保留给应用操作。");
                let mut names = std::collections::HashSet::new();
                let duplicate_count = self.controller.model.tags.rules.iter().filter(|rule| {
                    !names.insert((rule.tree, rule.parent, folder::tagging::tag_name_key(&rule.name)))
                }).count();
                if duplicate_count > 0 {
                    ui.horizontal(|ui| {
                        ui.colored_label(egui::Color32::YELLOW, format!("发现 {duplicate_count} 个同级重复标签"));
                        if ui.button("查看并合并").clicked() {
                            self.view.tag_merge_confirmation = Some(TagMergeConfirmation {
                                generation: self.controller.model.scan_generation,
                                revision: self.controller.model.tags.rules_revision(),
                                duplicate_count,
                            });
                        }
                    });
                }
                ui.add_space(8.0);
                ui.columns(2, |columns| {
                    columns[0].set_min_width(390.0);
                    columns[0].group(|ui| {
                        ui.heading("标签列表");
                        egui::ScrollArea::vertical().max_height(520.0).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label("新维度"); ui.text_edit_singleline(&mut self.view.dimension_name);
                                if ui.button("添加维度").clicked() {
                                    let dimension = folder::tagging::TagDimension { id: TagTree::Dimension(0), name: self.view.dimension_name.clone(), order: self.controller.model.tags.dimensions.len() as u32 };
                                    let revision = self.controller.model.tags.rules_revision();
                                    match self.controller.save_dimension(dimension, &revision) { Ok(()) => self.view.dimension_name.clear(), Err(e) => self.controller.model.message = e }
                                }
                            });
                            for dimension in self.controller.model.tags.dimensions.clone() {
                                let tree = dimension.id;
                                ui.separator();
                                ui.horizontal(|ui| {
                                    ui.heading(&dimension.name);
                                    if ui.small_button("重命名维度").clicked() {
                                        self.view.dimension_edit = Some(DimensionEdit {
                                            generation: self.controller.model.scan_generation,
                                            revision: self.controller.model.tags.rules_revision(),
                                            dimension: dimension.clone(),
                                        });
                                    }
                                    if ui.small_button("＋ 根标签").clicked() {
                                        self.controller.model.draft_rule = empty_rule(tree, None);
                                    }
                                });
                                let mut save = false;
                                let mut cancel = false;
                                if let Some(edit) = self.view.dimension_edit.as_mut().filter(|edit| edit.dimension.id == tree) {
                                    ui.horizontal(|ui| {
                                        ui.add(egui::TextEdit::singleline(&mut edit.dimension.name).id_salt(("dimension-name", tree)).desired_width(160.0));
                                        save = ui.button("保存维度").clicked();
                                        cancel = ui.button("取消重命名").clicked();
                                    });
                                }
                                if save {
                                    let edit = self.view.dimension_edit.as_ref().unwrap();
                                    match self.controller.save_dimension(edit.dimension.clone(), &edit.revision) {
                                        Ok(()) => self.view.dimension_edit = None,
                                        Err(error) => self.controller.model.message = error,
                                    }
                                } else if cancel {
                                    self.view.dimension_edit = None;
                                }
                                let mut rules: Vec<_> = self.controller.model.tags.rules.iter().filter(|rule| rule.tree == tree).cloned().collect();
                                rules.sort_by_key(|rule| (self.controller.tag_depth(rule.id), rule.order, rule.id));
                                for rule in rules {
                                    ui.horizontal(|ui| {
                                        let indent = (self.controller.tag_depth(rule.id) * 16) as f32;
                                        ui.add_space(indent.min(ui.available_width() * 0.2));
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if ui.small_button("＋ 子级").on_hover_text("在此标签下新增子标签").clicked() {
                                                self.controller.model.draft_rule = empty_rule(tree, Some(rule.id));
                                            }
                                            if super::formatting::tag_choice(ui, self.controller.model.draft_rule.id == rule.id, &rule.name, rule.shortcut.as_deref()).clicked() {
                                                self.controller.model.draft_rule = rule.clone();
                                            }
                                        });
                                    });
                                }
                            }
                        });
                    });
                    columns[1].group(|ui| {
                        ui.heading(if self.controller.model.draft_rule.id == 0 { "新建标签" } else { "编辑标签" });
                        ui.label(if self.controller.model.draft_rule.id == 0 { "填写标签信息后点击“保存标签”。" } else { "修改后保存会立即更新项目数据库。" });
                        ui.add_space(6.0);
                        egui::Grid::new("tag-rule-editor")
                            .num_columns(2)
                            .spacing([12.0, 12.0])
                            .show(ui, |ui| {
                                ui.label("所属维度");
                                ui.label(self.controller.model.tags.dimensions.iter().find(|dimension| dimension.id == self.controller.model.draft_rule.tree).map(|dimension| dimension.name.as_str()).unwrap_or("维度"));
                                ui.end_row();
                                ui.label("名称");
                                ui.add(egui::TextEdit::singleline(&mut self.controller.model.draft_rule.name).desired_width(250.0));
                                ui.end_row();
                                ui.label("上级标签");
                                let parent_name = self.controller.model.draft_rule.parent.and_then(|id| self.controller.model.tags.rules.iter().find(|r| r.id == id)).map(|r| r.name.as_str()).unwrap_or("根标签");
                                egui::ComboBox::from_id_salt("rule-parent").selected_text(parent_name).show_ui(ui, |ui| {
                                    ui.selectable_value(&mut self.controller.model.draft_rule.parent, None, "根标签");
                                    for rule in self.controller.model.tags.rules.iter().filter(|r| r.tree == self.controller.model.draft_rule.tree && r.id != self.controller.model.draft_rule.id) {
                                        ui.selectable_value(&mut self.controller.model.draft_rule.parent, Some(rule.id), &rule.name);
                                    }
                                });
                                ui.end_row();
                                ui.label("快捷键");
                                let mut shortcut = self.controller.model.draft_rule.shortcut.clone().unwrap_or_default();
                                if ui.add(egui::TextEdit::singleline(&mut shortcut).desired_width(150.0)).changed() {
                                    self.controller.model.draft_rule.shortcut = Some(shortcut);
                                }
                                ui.end_row();
                                ui.label("排序顺序");
                                ui.add(egui::DragValue::new(&mut self.controller.model.draft_rule.order));
                                ui.end_row();
                                ui.label("极短素材提示");
                                egui::ComboBox::from_id_salt("short-rule")
                                    .selected_text(match self.controller.model.draft_rule.ignore_short_media { None => "继承上级", Some(true) => "忽略提示", Some(false) => "显示提示" })
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(&mut self.controller.model.draft_rule.ignore_short_media, None, "继承上级");
                                        ui.selectable_value(&mut self.controller.model.draft_rule.ignore_short_media, Some(true), "忽略提示");
                                        ui.selectable_value(&mut self.controller.model.draft_rule.ignore_short_media, Some(false), "显示提示");
                                    });
                                ui.end_row();
                            });
                        let name_too_long = self.controller.model.draft_rule.name.trim().len() > folder::tagging::MAX_TAG_NAME_BYTES;
                        if name_too_long {
                            ui.colored_label(egui::Color32::LIGHT_RED, "标签名称不能超过 512 个 UTF-8 字节");
                        }
                        if self.controller.model.draft_rule.shortcut.as_ref().is_some_and(|key| !key.trim().is_empty()) {
                            if self.controller.model.draft_rule.shortcut.as_deref().is_some_and(folder::tagging::is_reserved_shortcut) {
                                ui.colored_label(egui::Color32::LIGHT_RED, "Ctrl/Command+R/D/I/O 用于应用操作，请选择其他标签快捷键");
                            }
                            if let Err(error) = validate_shortcut(self.controller.model.draft_rule.shortcut.as_deref().unwrap()) {
                                ui.colored_label(egui::Color32::LIGHT_RED, error);
                            }
                        }
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            if ui.add_enabled(!name_too_long, egui::Button::new("保存标签")).clicked() {
                                self.controller.save_draft_rule();
                            }
                            if self.controller.model.draft_rule.id != 0 && ui.button("删除此标签及子级").clicked() {
                                self.controller.delete_draft_rule();
                            }
                        });
                        if self.controller.model.draft_rule.id != 0 {
                            ui.label("删除会同时移除子标签及素材上的对应标记。");
                        }
                    });
                });
            });
        self.controller.model.show_rules = open;
        if !open {
            self.view.tag_merge_confirmation = None;
            self.view.dimension_edit = None;
        }
        self.show_tag_merge_confirmation(context);
    }

    fn show_tag_merge_confirmation(&mut self, context: &egui::Context) {
        let Some(confirmation) = &self.view.tag_merge_confirmation else {
            return;
        };
        let response = egui::Modal::new(egui::Id::new("tag-merge-confirmation"))
            .show(context, |ui| {
                ui.set_width(420.0);
                ui.heading("合并重复标签");
                ui.label(format!("当前有 {} 个同级重复标签（忽略首尾空白及英文字母大小写）。", confirmation.duplicate_count));
                ui.label("最早创建的标签将保留 ID、快捷键和设置；其余重复标签的子标签和素材标记将转移到该标签，合并后重复的子标签也会递归处理。");
                ui.label("源文件和显示名称保持不变。合并成功后将清空当前编辑草稿。");
                ui.horizontal(|ui| {
                    if ui.button("取消").clicked() { ui.close(); }
                    ui.button("确认合并").clicked()
                }).inner
            });
        let confirmed = response.inner;
        if confirmed || response.should_close() {
            let confirmation = self.view.tag_merge_confirmation.take().unwrap();
            if confirmed
                && let Err(error) = self
                    .controller
                    .merge_duplicate_rules(&confirmation.revision)
            {
                self.controller.model.message = error;
            }
        }
    }
    pub(crate) fn show_organize_plan(&mut self, context: &egui::Context) {
        if !self.controller.model.show_organize_plan {
            return;
        }
        let mut open = self.controller.model.show_organize_plan;
        let mut close_requested = false;
        egui::Window::new("按分类与镜头整理目录")
            .open(&mut open)
            .default_size([820.0, 560.0])
            .resizable(true)
            .show(context, |ui| {
                ui.add(egui::Label::new("先预览完整移动计划，再执行。目标目录按“分类层级 / 镜头类别层级”生成；镜头类别可选，未分类素材保留在原位置。").wrap());
                ui.add(egui::Label::new("同名文件会自动追加 _1、_2 等序号，不会覆盖已有素材。移动记录会写入项目图数据库。").wrap());
                let ready = self.controller.model.organize_plan.iter().filter(|entry| entry.state.is_ok() && entry.source != entry.destination).count();
                let unchanged = self.controller.model.organize_plan.iter().filter(|entry| entry.source == entry.destination).count();
                let blocked = self.controller.model.organize_plan.iter().filter(|entry| entry.state.is_err()).count();
                ui.add_space(6.0);
                ui.label(format!("计划 {} 项：可移动 {}，已在目标位置 {}，预检受阻 {}", self.controller.model.organize_plan.len(), ready, unchanged, blocked));
                let mut verify_hash = self.controller.model.preferences.copy_verify_hash;
                if ui.add_enabled(self.controller.model.config_error.is_none(), egui::Checkbox::new(&mut verify_hash, "复制后校验文件内容（哈希）")).changed()
                    && let Err(error) = self.controller.set_copy_verification(verify_hash) {
                        self.controller.model.message = error;
                    }
                ui.add(egui::Label::new("需要复制文件数据时生效。校验会增加读取时间；关闭后仍检查文件大小。此设置保存在当前项目。").wrap());
                ui.separator();
                egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                    egui::Grid::new("organize-plan-grid").striped(true).show(ui, |ui| {
                        ui.strong("当前路径");
                        ui.strong("目标路径");
                        ui.strong("状态");
                        ui.end_row();
                        let root = self.controller.model.project_root.as_deref();
                        for entry in &self.controller.model.organize_plan {
                            let source = root.and_then(|path| entry.source.strip_prefix(path).ok()).unwrap_or(&entry.source);
                            let destination = root.and_then(|path| entry.destination.strip_prefix(path).ok()).unwrap_or(&entry.destination);
                            ui.label(source.display().to_string()).on_hover_text(source.display().to_string());
                            ui.label(destination.display().to_string()).on_hover_text(destination.display().to_string());
                            let (label, color) = if entry.source == entry.destination {
                                ("无需移动".to_string(), egui::Color32::GRAY)
                            } else if let Err(error) = &entry.state {
                                (error.clone(), egui::Color32::LIGHT_RED)
                            } else {
                                ("待整理".to_string(), egui::Color32::LIGHT_GREEN)
                            };
                            ui.colored_label(color, label);
                            ui.end_row();
                        }
                    });
                });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("重新生成计划").clicked() {
                        self.controller.prepare_organization();
                    }
                    if ui.add_enabled(ready > 0, egui::Button::new("执行可移动项")).clicked() {
                        match self.controller.execute_organization(&repaint(context)) {
                            Ok(()) => close_requested = true,
                            Err(error) => self.controller.model.message = error,
                        }
                    }
                    if ui.button("关闭").clicked() {
                        close_requested = true;
                    }
                });
            });
        self.controller.model.show_organize_plan = open && !close_requested;
    }
    pub(crate) fn proxy_location_dialog(&mut self, context: &egui::Context) {
        if !self.controller.model.show_proxy_location {
            return;
        }
        let Some(root) = self.controller.model.project_root.clone() else {
            return;
        };
        let mut choice = None;
        let mut reload = false;
        let mut open = true;
        egui::Window::new("代理缓存位置")
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(context, |ui| {
                if let Some(error) = &self.controller.model.config_error {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        format!("项目 config.json 无法读取：{error}"),
                    );
                    ui.label("请修复配置文件后重新读取，原文件不会被覆盖。");
                    reload = ui.button("重新读取配置").clicked();
                    return;
                }
                ui.label("此项目的预览代理保存在什么位置？");
                ui.label("按需生成短片段；可启用闲时准备。设置保存在项目内的 .dit-folder/config.json。");
                if let Some(directory) = self.controller.model.preferences.resolved_proxy_directory(&root) {
                    ui.label(format!("当前：{}", directory.display()));
                }
                ui.add_space(8.0);
                if ui
                    .button("项目文件夹内")
                    .on_hover_text(root.join(".dit-folder/proxies").display().to_string())
                    .clicked()
                {
                    choice = Some(root.clone());
                }
                if ui.button("选择其他位置…").clicked() {
                    choice = rfd::FileDialog::new()
                        .set_title("选择代理缓存的存储位置")
                        .pick_folder();
                }
                ui.label("项目内缓存放在 .dit-folder/proxies；外部位置使用 .folder-dit-proxies 子文件夹。");
                ui.label("更换位置不会移动或删除旧缓存。");
            });
        if reload {
            self.controller.load_project_config();
        } else if let Some(base) = choice {
            self.controller.set_proxy_location(base);
        } else if !open {
            self.controller.close_proxy_location();
        }
    }
    pub(crate) fn choose_project_folder(&mut self, context: &egui::Context) {
        self.controller.pause_idle_proxy();
        let Some(path) = rfd::FileDialog::new()
            .set_title("选择 Folder DIT 项目文件夹")
            .pick_folder()
        else {
            return;
        };
        self.controller.open_project(path, &repaint(context));
    }

    pub(crate) fn import_tag_database(&mut self) {
        if self.controller.model.tag_path.is_none() {
            self.controller.model.message = "请先打开项目，再导入标签数据库".into();
            return;
        }
        let Some(source) = rfd::FileDialog::new()
            .set_title("导入项目标签数据库")
            .add_filter("项目数据库", &["lbug", "sqlite3", "sqlite", "db"])
            .pick_file()
        else {
            return;
        };
        self.controller.import_tag_database(source);
    }

    pub(crate) fn export_tag_database(&mut self) {
        if self.controller.model.tag_path.is_none() {
            self.controller.model.message = "请先打开项目，再导出标签数据库".into();
            return;
        }
        let Some(destination) = rfd::FileDialog::new()
            .set_title("导出项目标签数据库")
            .add_filter("LadybugDB", &["lbug"])
            .set_file_name("folder-dit.lbug")
            .save_file()
        else {
            return;
        };
        self.controller.export_tag_database(destination);
    }

    pub(crate) fn export_selected_range(&mut self, context: &egui::Context) {
        let Some((source, start, end)) = self.controller.prepare_video_export() else {
            return;
        };
        let stem = source.file_stem().unwrap_or_default().to_string_lossy();
        let Some(destination) = rfd::FileDialog::new()
            .set_title("导出选中范围（保留原视频）")
            .add_filter("MP4 视频", &["mp4"])
            .set_file_name(format!("{stem}_{start:.3}-{end:.3}.mp4"))
            .save_file()
        else {
            return;
        };
        self.controller
            .export_selected_range(destination, &repaint(context));
    }
}
