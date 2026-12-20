use super::*;

#[derive(Clone, PartialEq, serde::Deserialize, Action)]
#[action(namespace = folder_desktop, no_json)]
pub(super) struct MenuCommand {
    command: String,
}

#[cfg(target_os = "macos")]
actions!(folder_desktop, [Hide, HideOthers]);

pub(super) fn init_platform_menus(_cx: &mut App) {
    #[cfg(target_os = "macos")]
    {
        _cx.on_action(|_: &Hide, cx| cx.hide());
        _cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
        _cx.bind_keys([
            KeyBinding::new("cmd-h", Hide, None),
            KeyBinding::new("alt-cmd-h", HideOthers, None),
            KeyBinding::new(
                "cmd-,",
                MenuCommand {
                    command: "preferences".into(),
                },
                None,
            ),
            KeyBinding::new(
                "cmd-o",
                MenuCommand {
                    command: "open".into(),
                },
                None,
            ),
        ]);
    }
}

impl Desktop {
    fn menu_headings(&self) -> [(&'static str, &'static str); 4] {
        [
            ("file", self.t("File", "文件")),
            ("project", self.t("Project", "项目")),
            ("settings", self.t("Settings", "设置")),
            ("workspace", self.t("Workspace", "工作区")),
        ]
    }

    pub(super) fn toolbar(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let name = self.state()["projectRoot"]
            .as_str()
            .and_then(|path| path.rsplit(['/', '\\']).next())
            .unwrap_or(self.t("No project open", "尚未打开项目"));
        let mut bar = div()
            .h_flex()
            .flex_none()
            .min_h(rems(40. / 16.))
            .px_3()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex_1()
                    .truncate()
                    .text_size(rems(14. / 16.))
                    .child(name.to_owned()),
            );
        for (id, label) in self
            .menu_headings()
            .into_iter()
            .filter(|_| !cfg!(target_os = "macos"))
        {
            bar = bar.child(
                Button::new(id)
                    .ghost()
                    .small()
                    .h(rems(30. / 16.))
                    .px_3()
                    .label(label)
                    .selected(self.menu == Some(id))
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.menu.is_some() && this.menu != Some(id) {
                            this.menu = Some(id);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.menu = if this.menu == Some(id) {
                            None
                        } else {
                            Some(id)
                        };
                        if this.menu.is_none() {
                            this.focus.focus(window, cx);
                        }
                        cx.notify();
                    })),
            );
        }
        bar.child(
            Button::new("sharing")
                .ghost()
                .small()
                .h(rems(30. / 16.))
                .px_3()
                .label(if self.snapshot["session"]["sharing"] == true {
                    self.t("Sharing", "正在共享")
                } else {
                    self.t("LAN collaboration", "局域网协作")
                })
                .on_click(
                    cx.listener(|this, _, window, cx| this.open_panel(Panel::Sharing, window, cx)),
                ),
        )
        .child(
            Button::new("fullscreen")
                .ghost()
                .small()
                .icon(if window.is_fullscreen() {
                    IconName::Minimize
                } else {
                    IconName::Maximize
                })
                .tooltip(self.t("Fullscreen", "全屏"))
                .on_click(|_, window, _| window.toggle_fullscreen()),
        )
    }
    pub(super) fn open_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.panel = Some(panel);
        if panel == Panel::Video {
            self.video_draft = self.state()["preferences"]["video"].clone();
            self.video_context = self.snapshot.clone();
        }
        if panel == Panel::Settings {
            self.set_value(
                "idle",
                self.state()["preferences"]["idleSeconds"].to_string(),
                window,
                cx,
            );
        }
        cx.notify();
    }
    pub(super) fn menu_entries(&self, menu: &str) -> Vec<(&'static str, &'static str)> {
        let mut entries = match menu {
            "file" => vec![
                ("open", self.t("Choose project folder…", "选择项目文件夹…")),
                ("refresh", self.t("Refresh scan", "刷新扫描")),
                (
                    "import",
                    self.t("Import project database…", "导入项目数据库…"),
                ),
                (
                    "export",
                    self.t("Export project database…", "导出项目数据库…"),
                ),
                ("browser", self.t("Open browser view", "打开浏览器界面")),
                ("close", self.t("Close application", "关闭应用")),
            ],
            "project" => vec![
                ("labels", self.t("Generate all names", "批量生成名称")),
                (
                    "organize",
                    self.t("Organize media by category…", "按分类整理媒体文件…"),
                ),
            ],
            "settings" => vec![
                ("preferences", self.t("Preferences…", "偏好设置…")),
                ("rules", self.t("Tag Settings", "标签设置")),
                ("video", self.t("Video processing…", "视频处理…")),
                ("proxy", self.t("Proxy location…", "代理位置…")),
                ("tools", self.t("FFmpeg tools…", "FFmpeg 工具…")),
                ("guide", self.t("Getting started…", "入门指南…")),
            ],
            _ => vec![
                ("balanced", self.t("Balanced layout", "均衡布局")),
                ("preview", self.t("Preview first", "预览优先")),
                ("classification", self.t("Classification first", "分类优先")),
            ],
        };
        if menu == "workspace" {
            entries.push(("panel-sizes", self.t("Panel sizes…", "面板大小…")));
            entries.push(("rules", self.t("Tag Settings", "标签设置")));
            entries.push(("workspace-preview", self.t("Preview", "预览")));
            entries.push(("video-map", self.t("Video Map", "视频地图")));
            entries.extend([
                ("panel0", self.t("Preview", "预览")),
                ("panel1", self.t("Media library", "素材管理")),
                ("panel2", self.t("Media strip", "素材串")),
                ("panel3", self.t("Classification", "分类操作区")),
                ("panel4", self.t("Media information", "素材信息")),
                (
                    "balanced",
                    self.t("Reset workspace layout", "重置工作区布局"),
                ),
            ]);
        }
        entries
    }

    fn menu_label(&self, action: &str, title: &str) -> String {
        let selected = action
            .strip_prefix("panel")
            .and_then(|value| value.parse::<usize>().ok())
            .is_some_and(|index| self.visible[index])
            || (action == "rules" && self.page == WorkspacePage::Tags)
            || (action == "workspace-preview" && self.page == WorkspacePage::Preview)
            || (action == "video-map" && self.page == WorkspacePage::Map);
        format!("{}{}", if selected { "✓  " } else { "" }, title)
    }

    pub(super) fn sync_platform_menus(&mut self, _cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        {
            let state = (self.english, self.visible, self.page);
            if self.platform_menu_state == Some(state) {
                return;
            }
            self.platform_menu_state = Some(state);
            let mut menus = vec![Menu {
                disabled: false,
                name: "Folder DIT".into(),
                items: vec![
                    MenuItem::action(
                        self.t("Preferences…", "偏好设置…"),
                        MenuCommand {
                            command: "preferences".into(),
                        },
                    ),
                    MenuItem::separator(),
                    MenuItem::os_submenu(self.t("Services", "服务"), SystemMenuType::Services),
                    MenuItem::separator(),
                    MenuItem::action(self.t("Hide Folder DIT", "隐藏 Folder DIT"), Hide),
                    MenuItem::action(self.t("Hide Others", "隐藏其他"), HideOthers),
                    MenuItem::separator(),
                    MenuItem::action(self.t("Quit Folder DIT", "退出 Folder DIT"), Quit),
                ],
            }];
            for (id, label) in self.menu_headings() {
                menus.push(Menu {
                    disabled: false,
                    name: label.into(),
                    items: self
                        .menu_entries(id)
                        .into_iter()
                        .map(|(action, title)| {
                            MenuItem::action(
                                self.menu_label(action, title),
                                MenuCommand {
                                    command: action.into(),
                                },
                            )
                        })
                        .collect(),
                });
                if id == "file" {
                    menus.push(Menu {
                        disabled: false,
                        name: self.t("Edit", "编辑").into(),
                        items: vec![
                            MenuItem::os_action(
                                self.t("Undo", "撤销"),
                                input::Undo,
                                OsAction::Undo,
                            ),
                            MenuItem::os_action(
                                self.t("Redo", "重做"),
                                input::Redo,
                                OsAction::Redo,
                            ),
                            MenuItem::separator(),
                            MenuItem::os_action(self.t("Cut", "剪切"), input::Cut, OsAction::Cut),
                            MenuItem::os_action(
                                self.t("Copy", "复制"),
                                input::Copy,
                                OsAction::Copy,
                            ),
                            MenuItem::os_action(
                                self.t("Paste", "粘贴"),
                                input::Paste,
                                OsAction::Paste,
                            ),
                            MenuItem::os_action(
                                self.t("Select All", "全选"),
                                input::SelectAll,
                                OsAction::SelectAll,
                            ),
                        ],
                    });
                }
            }
            _cx.set_menus(menus);
        }
    }

    pub(super) fn on_menu_command(
        &mut self,
        action: &MenuCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.panel.is_none() {
            self.menu_action(&action.command, window, cx);
            cx.notify();
        }
    }

    pub(super) fn menu_overlay(&self, _window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let entries = self.menu_entries(self.menu.unwrap_or("file"));
        let mut menu = div()
            .occlude()
            .v_flex()
            .w(rems(280. / 16.))
            .p_2()
            .gap_1()
            .bg(cx.theme().popover)
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .shadow_lg();
        for (index, (action, title)) in entries.into_iter().enumerate() {
            let action = action.to_owned();
            menu = menu.child(
                Button::new(("menu-item", index))
                    .ghost()
                    .small()
                    .w_full()
                    .min_h(rems(34. / 16.))
                    .px_3()
                    .justify_start()
                    .label(self.menu_label(&action, title))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        // Popup item handles disappear with the menu. Give a
                        // modal a live workspace target to restore on close.
                        this.focus.focus(window, cx);
                        this.menu = None;
                        this.menu_action(&action, window, cx);
                        cx.notify();
                    })),
            );
        }
        let right = match self.menu {
            Some("file") => 350.,
            Some("project") => 280.,
            Some("settings") => 220.,
            _ => 150.,
        };
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .absolute()
                    .top(rems(40. / 16.))
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.menu = None;
                            this.focus.focus(window, cx);
                            cx.notify();
                        }),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .top(rems(40. / 16.))
                    .right(rems(right / 16.))
                    .child(menu),
            )
    }
    pub(super) fn menu_action(
        &mut self,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            "video-map" => self.switch_page(WorkspacePage::Map, window, cx),
            "workspace-preview" => self.switch_page(WorkspacePage::Preview, window, cx),
            "open" => self.dialog("chooseProject", false),
            "import" => self.dialog("importDatabase", false),
            "export" => self.dialog("exportDatabase", false),
            "refresh" => {
                self.send(json!({"type":"refresh"}));
            }
            "labels" => {
                self.send(json!({"type":"generate_all_labels"}));
            }
            "organize" => {
                self.send(json!({"type":"prepare_organization"}));
                self.open_panel(Panel::Organize, window, cx);
            }
            "close" => quit(cx),
            "browser" => {
                if let Err(error) = self.host.open_browser() {
                    self.error = Some(error);
                }
            }
            "panel-sizes" => self.open_panel(Panel::Layout, window, cx),
            "rules" => self.switch_page(WorkspacePage::Tags, window, cx),
            "preferences" => self.open_panel(Panel::Settings, window, cx),
            "video" => self.open_panel(Panel::Video, window, cx),
            "tools" => self.open_panel(Panel::Tools, window, cx),
            "guide" => self.open_panel(Panel::Guide, window, cx),
            "proxy" => self.open_panel(Panel::Proxy, window, cx),
            "balanced" | "preview" | "classification" => {
                self.preset = match action {
                    "preview" => 1,
                    "classification" => 2,
                    _ => 0,
                };
                self.visible = [true; 5];
                self.row_fractions = None;
                self.column_fractions = [None, None];
                self.layout_epoch += 1;
            }
            _ => {
                if let Some(index) = action
                    .strip_prefix("panel")
                    .and_then(|s| s.parse::<usize>().ok())
                    .filter(|index| *index < 5)
                {
                    self.visible[index] = !self.visible[index];
                    self.layout_epoch += 1;
                }
            }
        }
    }
}
