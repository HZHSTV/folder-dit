use super::*;

fn dialog_body() -> Div {
    div().v_flex().min_w_0().p_2().gap_4()
}

fn dialog_row() -> Div {
    div().h_flex().items_center().flex_wrap().py_1().gap_3()
}

fn dialog_action(id: impl Into<ElementId>) -> Button {
    Button::new(id).min_h(rems(36. / 16.)).px_4()
}

fn dialog_field(label: &'static str, input: impl IntoElement) -> Div {
    div().v_flex().gap_2().child(label).child(input)
}

fn rule_order_matches(saved: &Value, draft: &str) -> bool {
    draft.parse::<u32>().is_ok_and(|order| saved == order)
}

impl Desktop {
    fn dialog_command_button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        command: Value,
        cx: &Context<Self>,
    ) -> Button {
        self.command_button(id, label, command, cx)
            .min_h(rems(36. / 16.))
            .px_4()
    }

    fn dialog_file_button(
        &self,
        id: &'static str,
        label: &'static str,
        name: &'static str,
        cx: &Context<Self>,
    ) -> Button {
        self.dialog_button(id, label, name, cx)
            .min_h(rems(36. / 16.))
            .px_4()
    }

    pub(super) fn overlay(&self, window: &mut Window, cx: &Context<Self>) -> impl IntoElement {
        let title = match self.panel {
            Some(Panel::Settings) => self.t("Preferences", "偏好设置"),
            Some(Panel::Layout) => self.t("Panel sizes", "面板大小"),
            Some(Panel::Sharing) => self.t("Local-network collaboration", "局域网协作"),
            Some(Panel::Video) => self.t("Video processing", "视频处理"),
            Some(Panel::Tools) => self.t("FFmpeg video tools", "FFmpeg 视频工具"),
            Some(Panel::Proxy) => self.t("Proxy location", "代理位置"),
            Some(Panel::Organize) => {
                self.t("Organize by category and shot", "按分类与镜头整理目录")
            }
            _ => self.t("Confirm", "确认"),
        };
        let content = match self.panel {
            Some(Panel::Settings) => self.settings(cx).into_any_element(),
            Some(Panel::Layout) => self.layout_controls(window, cx).into_any_element(),
            Some(Panel::Sharing) => self.sharing(cx).into_any_element(),
            Some(Panel::Video) => self.video_settings(cx).into_any_element(),
            Some(Panel::Tools) => self.tools(cx).into_any_element(),
            Some(Panel::Proxy) => self.proxy(cx).into_any_element(),
            Some(Panel::Organize) => self.organization(cx).into_any_element(),
            _ => self.confirmation(cx).into_any_element(),
        };
        let _ = window;
        div()
            .absolute()
            .occlude()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::black().opacity(0.55))
            .child(
                div()
                    .id("dialog")
                    .role(Role::Dialog)
                    .aria_label(title)
                    .aria_modal(true)
                    .track_focus(&self.dialog_focus)
                    .focus_trap("workspace-dialog-trap", &self.dialog_focus)
                    .on_key_down(cx.listener(Self::keyboard))
                    .occlude()
                    .v_flex()
                    .w(rems(
                        if matches!(self.panel, Some(Panel::Organize)) {
                            900. / 16.
                        } else {
                            560. / 16.
                        },
                    ))
                    .max_w(relative(0.95))
                    .max_h(relative(0.9))
                    .p_6()
                    .gap_5()
                    .bg(cx.theme().background)
                    .rounded_lg()
                    .shadow_lg()
                    .child(
                        div()
                            .h_flex()
                            .flex_none()
                            .justify_between()
                            .items_center()
                            .child(div().text_lg().font_weight(FontWeight::BOLD).child(title))
                            .child(
                                dialog_action("close-dialog")
                                    .w(rems(36. / 16.))
                                    .px_0()
                                    .label("×").accessibility_label(self.t("Close dialog", "关闭对话框"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_panel();
                                        this.confirm = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("dialog-content")
                            .overflow_y_scroll()
                            .min_h_0()
                            .child(content)
                            .when_some(self.error.clone(), |content, error| {
                                content.child(
                                    div()
                                        .p_3()
                                        .text_color(cx.theme().danger)
                                        .child(self.display_error(&error)),
                                )
                            }),
                    )
                    .child(
                        dialog_row().flex_none().justify_end().when(self.panel == Some(Panel::Video), |footer| {
                            footer.child(dialog_action("save-video").min_w(rems(80. / 16.)).primary().label(self.t("Save", "保存"))
                                .disabled(self.state()["exporting"] == true)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let command = json!({"type":"video_acceleration", "decode":this.video_draft["decode"], "encode":this.video_draft["encode"]});
                                    match this.host.command(command, &this.video_context) {
                                        Ok(()) => this.panel = None,
                                        Err(error) => this.error = Some(error),
                                    }
                                    cx.notify();
                                })))
                        }).child(
                            dialog_action("done-dialog")
                                .min_w(rems(80. / 16.))
                                .label(self.t("Done", "完成"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close_panel();
                                    cx.notify();
                                })),
                        ),
                    ),
            )
    }

    fn settings(&self, cx: &Context<Self>) -> impl IntoElement {
        let mut content = dialog_body();
        let project_ready =
            self.state()["projectRoot"].is_string() && self.state()["organizing"] != true;
        let mut destinations = dialog_row().px_3();
        for (action, title) in self
            .menu_entries("settings")
            .into_iter()
            .filter(|(action, _)| *action != "preferences")
        {
            let enabled = match action {
                "tools" => self.state()["exporting"] != true && self.state()["organizing"] != true,
                "video" => {
                    project_ready
                        && self.state()["configError"].is_null()
                        && self.state()["exporting"] != true
                }
                _ => project_ready,
            };
            destinations = destinations.child(
                dialog_action(action)
                    .label(title)
                    .disabled(!enabled)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_panel();
                        this.menu_action(action, window, cx);
                        if action == "rules" && this.page == WorkspacePage::Tags {
                            // The invoking control may belong to the now-hidden Preview page.
                            // Restore keyboard focus to the selected workspace tab on dismissal.
                            this.dialog_return = Some(this.page_focus[0].clone());
                        }
                        cx.notify();
                    })),
            );
        }
        content = content.child(destinations);
        let mut text_size = dialog_row().px_3().child(
            div()
                .w(rems(88. / 16.))
                .flex_none()
                .child(self.t("UI scale", "界面缩放")),
        );
        for (index, scale) in [1., 1.25, 1.5, 2.].into_iter().enumerate() {
            text_size = text_size.child(
                dialog_action(("ui-scale", index))
                    .label(format!("{:.0}%", scale * 100.))
                    .choice(self.ui_scale == scale)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ui_scale = scale;
                        Theme::update(cx, |theme| theme.font_size = px(16. * scale));
                        this.layout_epoch += 1;
                        this.reveal_selection(window, cx);
                        cx.notify();
                    })),
            );
        }
        content = content.child(text_size);
        let mut appearance = div()
            .h_flex()
            .flex_wrap()
            .items_center()
            .px_3()
            .py_1()
            .gap_3()
            .child(
                div()
                    .w(rems(88. / 16.))
                    .flex_none()
                    .child(self.t("Appearance", "外观")),
            );
        for (mode, label) in [
            ("auto", self.t("System", "跟随系统")),
            ("light", self.t("Light", "浅色")),
            ("dark", self.t("Dark", "深色")),
        ] {
            appearance = appearance.child(
                self.dialog_command_button(
                    SharedString::from(format!("appearance-{mode}")),
                    label,
                    json!({"type":"appearance","mode":mode}),
                    cx,
                )
                .min_h(rems(36. / 16.))
                .px_4()
                .choice(self.state()["appearance"]["mode"] == mode),
            );
        }
        content = content.child(appearance);
        let mut language = div()
            .h_flex()
            .flex_wrap()
            .items_center()
            .px_3()
            .py_1()
            .gap_3()
            .child(
                div()
                    .w(rems(88. / 16.))
                    .flex_none()
                    .child(self.t("Language", "语言")),
            );
        for (value, label) in [
            ("auto", self.t("System", "跟随系统")),
            ("en", "English"),
            ("zh-CN", "简体中文"),
        ] {
            language = language.child(
                self.dialog_command_button(
                    SharedString::from(format!("language-{value}")),
                    label,
                    json!({"type":"language","language":value}),
                    cx,
                )
                .min_h(rems(36. / 16.))
                .px_4()
                .choice(self.state()["appearance"]["language"] == value),
            );
        }
        content = content.child(language);
        for (id, title, current, kind) in [
            (
                "fullscreen-default",
                self.t("Use fullscreen by default", "默认使用全屏"),
                self.state()["appearance"]["fullscreen"] == true,
                "fullscreen_default",
            ),
            (
                "autoplay",
                self.t("Autoplay videos", "自动播放视频"),
                self.state()["preferences"]["autoplay"] == true,
                "autoplay",
            ),
            (
                "idle-render",
                self.t("Prepare other videos while idle", "闲时准备其他视频代理"),
                self.state()["preferences"]["idleRender"] == true,
                "idle_render",
            ),
            (
                "verify-copy",
                self.t(
                    "Verify copied files with hashes",
                    "复制后校验文件内容（哈希）",
                ),
                self.state()["preferences"]["copyVerifyHash"] == true,
                "copy_verification",
            ),
        ] {
            content = content.child(
                self.dialog_command_button(
                    id,
                    format!("{}  {title}", if current { "☑" } else { "☐" }),
                    json!({"type":kind,"enabled":!current}),
                    cx,
                )
                .toggled(current)
                .w_full()
                .min_h(rems(40. / 16.))
                .px_3()
                .justify_start(),
            );
        }
        content.child(
            div()
                .h_flex()
                .px_3()
                .py_1()
                .gap_4()
                .items_center()
                .child(self.t("Idle delay (5–3600 seconds)", "闲时等待（5–3600 秒）"))
                .child(
                    Input::new(&self.inputs["idle"])
                        .aria_label(self.t("Background delay in seconds", "后台准备延迟（秒）"))
                        .min_h(rems(36. / 16.))
                        .w(rems(100. / 16.)),
                ),
        )
    }
    fn video_settings(&self, cx: &Context<Self>) -> impl IntoElement {
        let mut content = dialog_body();
        for (field, title) in [
            ("decode", self.t("Decode", "解码")),
            ("encode", self.t("Encode", "编码")),
        ] {
            let mut row = dialog_row()
                .px_3()
                .child(div().w(rems(88. / 16.)).child(title));
            for (mode, label) in [
                ("software", self.t("Software", "软件")),
                ("hardware", self.t("Hardware", "硬件")),
            ] {
                row = row.child(
                    dialog_action(SharedString::from(format!("{field}-{mode}")))
                        .small()
                        .label(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.video_draft[field] = json!(mode);
                            cx.notify();
                        }))
                        .choice(self.video_draft[field] == mode),
                );
            }
            content = content.child(row);
        }
        content
    }
    fn tools(&self, cx: &Context<Self>) -> impl IntoElement {
        dialog_body()
            .child(self.t(
                "Video preview, export and audio playback require FFmpeg, ffprobe and ffplay.",
                "视频预览、导出和音频播放需要 FFmpeg、ffprobe 与 ffplay。",
            ))
            .child(
                self.state()["mediaTools"]["error"]
                    .as_str()
                    .unwrap_or(self.t("Video tools are ready.", "视频工具已就绪。"))
                    .to_owned(),
            )
            .child(
                dialog_row()
                    .child(self.dialog_file_button(
                        "tools",
                        self.t("Choose ffmpeg…", "选择 ffmpeg…"),
                        "chooseMediaTools",
                        cx,
                    ))
                    .child(self.dialog_command_button(
                        "check-tools",
                        self.t("Recheck", "重新检测"),
                        json!({"type":"check_media_tools"}),
                        cx,
                    )),
            )
    }
    fn proxy(&self, cx: &Context<Self>) -> impl IntoElement {
        dialog_body()
            .child(self.t(
                "Choose a local folder for proxy video files.",
                "选择本地文件夹保存代理视频。",
            ))
            .child(
                dialog_row()
                    .child(
                        dialog_action("project-proxy")
                            .label(self.t("Use project folder", "使用项目文件夹"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.dialog("chooseProxyLocation", true);
                                cx.notify();
                            })),
                    )
                    .child(self.dialog_file_button(
                        "custom-proxy",
                        self.t("Choose folder…", "选择文件夹…"),
                        "chooseProxyLocation",
                        cx,
                    )),
            )
    }
    fn organization(&self, cx: &Context<Self>) -> impl IntoElement {
        let mut content = dialog_body().child(self.t(
            "Review physical file moves before executing. Existing files are never overwritten.",
            "执行前请检查实际文件移动计划；不会覆盖已有文件。",
        ));
        for entry in self.state()["organizePlan"]
            .as_array()
            .into_iter()
            .flatten()
        {
            content = content.child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .px_3()
                    .py_2()
                    .gap_3()
                    .child(entry["source"].as_str().unwrap_or("").to_owned())
                    .child("→")
                    .child(entry["destination"].as_str().unwrap_or("").to_owned())
                    .child(entry["error"].as_str().unwrap_or("").to_owned()),
            );
        }
        let enabled = self.state()["preferences"]["copyVerifyHash"] == true;
        content
            .child(
                self.dialog_command_button(
                    "verify-organization",
                    format!(
                        "{} {}",
                        if enabled { "☑" } else { "☐" },
                        self.t(
                            "Verify copied file contents (hash)",
                            "复制后校验文件内容（哈希）"
                        )
                    ),
                    json!({"type":"copy_verification","enabled":!enabled}),
                    cx,
                )
                .toggled(enabled)
                .justify_start()
                .min_h(rems(40. / 16.)),
            )
            .child(
                dialog_row()
                    .child(self.dialog_command_button(
                        "refresh-plan",
                        self.t("Regenerate plan", "重新生成计划"),
                        json!({"type":"prepare_organization"}),
                        cx,
                    ))
                    .child(
                        self.dialog_command_button(
                            "execute-plan",
                            self.t("Execute movable items", "执行可移动项"),
                            json!({"type":"execute_organization"}),
                            cx,
                        )
                        .disabled(
                            self.state()["organizing"] == true
                                || self.state()["organizePlan"]
                                    .as_array()
                                    .is_none_or(|plan| plan.is_empty()),
                        ),
                    )
                    .child(self.dialog_command_button(
                        "cancel-plan",
                        self.t("Cancel", "取消"),
                        json!({"type":"cancel_organization"}),
                        cx,
                    )),
            )
    }
    pub(super) fn close_panel(&mut self) {
        if self.panel == Some(Panel::Organize) {
            self.send(json!({"type":"close_organization"}));
        }
        if self.panel == Some(Panel::Proxy) {
            self.send(json!({"type":"close_proxy_dialog"}));
        }
        self.panel = None;
    }

    fn sharing(&self, cx: &Context<Self>) -> impl IntoElement {
        let session = &self.snapshot["session"];
        let mut content=dialog_body().child(self.t("Friends open the invitation in a browser on your trusted local network. Keep this app running.","朋友可在可信局域网内使用浏览器打开邀请链接，请保持此应用运行。"));
        if session["sharing"] == true {
            let url = session["inviteUrl"].as_str().unwrap_or("").to_owned();
            content = content.child(url.clone()).child(
                dialog_row()
                    .child(
                        dialog_action("copy-invite")
                            .small()
                            .label(self.t("Copy invitation", "复制邀请链接"))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(url.clone()))
                            }),
                    )
                    .child(
                        dialog_action("stop-sharing")
                            .small()
                            .label(self.t("Stop sharing", "停止共享"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Err(error) = this.host.sharing(None, &this.snapshot) {
                                    this.error = Some(error);
                                }
                                cx.notify();
                            })),
                    ),
            );
        } else {
            for (index, address) in session["addresses"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .enumerate()
            {
                let address = address.to_owned();
                content = content.child(
                    dialog_action(("share", index))
                        .justify_start()
                        .label(format!(
                            "{} {address}",
                            self.t("Share on", "在此地址开启共享")
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Err(error) =
                                this.host.sharing(Some(address.clone()), &this.snapshot)
                            {
                                this.error = Some(error);
                            }
                            cx.notify();
                        })),
                );
            }
        }
        content
    }

    pub(super) fn rules_workspace(&self, cx: &Context<Self>) -> impl IntoElement {
        div()
            .id("tag-settings-page")
            .role(Role::TabPanel)
            .aria_label(self.t("Tag Settings", "标签设置"))
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::BOLD)
                    .child(self.t("Tag Settings", "标签设置")),
            )
            .child(self.rules(cx))
    }

    fn rules(&self, cx: &Context<Self>) -> impl IntoElement {
        let compact = self
            .viewport
            .is_some_and(|size| size.width.as_f32() < 900. * self.ui_scale);
        let mut list = div()
            .id("rules-list")
            .v_flex()
            .w(if compact {
                relative(1.)
            } else {
                relative(0.44)
            })
            .flex_shrink_0()
            .overflow_y_scroll()
            .p_2()
            .gap_2();
        for dimension in self.state()["dimensions"].as_array().into_iter().flatten() {
            let tree = dimension["id"].as_str().unwrap_or_default().to_owned();
            let title = dimension["name"].as_str().unwrap_or_default().to_owned();
            let key = tree.clone();
            let edit_id = tree.clone();
            list = list.child(dialog_row().px_2().gap_2().child(div().flex_1().min_w_0().child(title.clone()))
                .child(dialog_action(SharedString::from(format!("edit-dimension-{tree}"))).small().label(self.t("Edit", "编辑")).accessibility_label(format!("{} {title}", self.t("Edit", "编辑"))).on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(dimension) = this.state()["dimensions"].as_array().into_iter().flatten().find(|d| d["id"] == edit_id) {
                        let name = dimension["name"].as_str().unwrap_or_default().to_owned();
                        this.editing_dimension = Some((edit_id.clone(), this.snapshot.clone()));
                        this.set_value("dimension", name, window, cx);
                    }
                    cx.notify();
                })))
                .child(dialog_action(SharedString::from(format!("new-{tree}"))).small().label(self.t("+ Label", "+ 标签")).accessibility_label(format!("{}: {title}", self.t("+ Label", "+ 标签"))).on_click(cx.listener(move |this, _, window, cx| {
                    this.edit_rule(json!({"id":0,"tree":key,"parent":null,"name":"","shortcut":null,"order":0,"ignoreShortMedia":null}),window,cx);
                }))));
            for rule in self.state()["rules"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|rule| rule["tree"] == tree)
            {
                let selected = rule["id"] == self.rule["id"];
                let shortcut = rule["shortcut"].as_str();
                let draft_shortcut = self.value("shortcut", cx);
                let shared = shortcut.is_some_and(|key| {
                    self.state()["rules"].as_array().is_some_and(|rules| {
                        rules
                            .iter()
                            .any(|other| other["id"] != rule["id"] && other["shortcut"] == key)
                    }) || (rule["id"] != self.rule["id"] && key == draft_shortcut)
                });
                let rule = rule.clone();
                let id = rule["id"].as_u64().unwrap_or(0);
                let path = self.tag_path(id);
                let row =
                    classification::tag_button(
                        dialog_action(("rule", id)).small(),
                        &path,
                        &path,
                        shortcut,
                    )
                    .justify_start()
                    .choice(selected)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.edit_rule(rule.clone(), window, cx)
                    }));
                list = list.child(if shared {
                    div()
                        .border_1()
                        .border_color(rgb(0xe5484d))
                        .child(row)
                        .into_any_element()
                } else {
                    row.into_any_element()
                });
            }
        }
        let mut editor = div().v_flex().flex_1().min_w_0().p_3().gap_3();
        if self.rule.is_object() {
            let name_too_long =
                self.value("name", cx).trim().len() > folder::tagging::MAX_TAG_NAME_BYTES;
            let name_label = self.t("Name", "名称");
            let length_error = self.t(
                "Tag names can use up to 512 UTF-8 bytes.",
                "标签名称不能超过 512 个 UTF-8 字节",
            );
            let accessible_name = if name_too_long {
                format!("{name_label} · {length_error}")
            } else {
                name_label.to_owned()
            };
            let tree = self.rule["tree"].as_str().unwrap_or("category");
            editor = editor
                .child(self.t("Tree", "所属树"))
                .child(
                    dialog_row().px_3().child(
                        self.state()["dimensions"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .find(|d| d["id"] == tree)
                            .and_then(|d| d["name"].as_str())
                            .unwrap_or(tree)
                            .to_owned(),
                    ),
                )
                .child(self.t("Parent tag", "上级标签"))
                .child(
                    dialog_action("parent-selector")
                        .w_full()
                        .justify_start()
                        .label(
                            self.rule["parent"]
                                .as_u64()
                                .map(|id| self.tag_path(id))
                                .unwrap_or_else(|| self.t("Root tag", "根标签").into()),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.rule_parent_open = !this.rule_parent_open;
                            cx.notify();
                        })),
                );
            if self.rule_parent_open {
                let mut parents = div()
                    .id("parents")
                    .v_flex()
                    .max_h(rems(200. / 16.))
                    .overflow_y_scroll()
                    .p_2()
                    .gap_2()
                    .child(
                        dialog_action("root-parent")
                            .small()
                            .w_full()
                            .justify_start()
                            .label(self.t("Root tag", "根标签"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.rule["parent"] = Value::Null;
                                this.rule_parent_open = false;
                                cx.notify();
                            })),
                    );
                for rule in self.state()["rules"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|r| r["tree"] == self.rule["tree"])
                {
                    let id = rule["id"].as_u64().unwrap_or(0);
                    if id == self.rule["id"].as_u64().unwrap_or(0) {
                        continue;
                    }
                    parents = parents.child(
                        dialog_action(("parent", id))
                            .small()
                            .w_full()
                            .justify_start()
                            .label(self.tag_path(id))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.rule["parent"] = json!(id);
                                this.rule_parent_open = false;
                                cx.notify();
                            })),
                    );
                }
                editor = editor.child(parents);
            }
            let shortcut = if self.shortcut_capturing {
                self.shortcut_capture_value.clone()
            } else {
                self.value("shortcut", cx)
            };
            let conflict = !shortcut.is_empty()
                && self.state()["rules"].as_array().is_some_and(|rules| {
                    rules.iter().any(|rule| {
                        rule["id"] != self.rule["id"]
                            && rule["tree"] == self.rule["tree"]
                            && rule["shortcut"] == shortcut
                    })
                });
            let shared = !shortcut.is_empty()
                && self.state()["rules"].as_array().is_some_and(|rules| {
                    rules
                        .iter()
                        .any(|rule| rule["id"] != self.rule["id"] && rule["shortcut"] == shortcut)
                });
            let capture_label: SharedString = if self.shortcut_capturing && shortcut.is_empty() {
                self.t("● Recording… press keys", "● 正在录入…请按键")
                    .into()
            } else if self.shortcut_capturing {
                format!("{} · {shortcut}", self.t("● Recording", "● 正在录入")).into()
            } else if shortcut.is_empty() {
                self.t("Click to record shortcut", "点击录入快捷键").into()
            } else {
                shortcut.clone().into()
            };
            editor=editor.child(dialog_field(name_label, Input::new(&self.inputs["name"]).aria_label(accessible_name).min_h(rems(36. / 16.))))
                .when(name_too_long, |editor| editor.child(div().id("tag-name-error").role(Role::Alert)
                    .aria_live(accesskit::Live::Assertive).aria_label(length_error)
                    .text_color(cx.theme().danger).child(length_error)))
                .child(dialog_field(self.t("Shortcut", "快捷键"),
                    div().v_flex().gap_2()
                        .child(div().border_1().when(self.shortcut_capturing, |field| field.border_2()).border_color(if shared { rgb(0xe5484d).into() } else if self.shortcut_capturing { cx.theme().ring } else { rgb(0x888888).into() })
                            .track_focus(&self.shortcut_focus)
                            .child(dialog_action("capture-shortcut").w_full().justify_start().label(capture_label)
                                .on_click(cx.listener(|this,_,window,cx|{
                                    if !this.shortcut_capturing {
                                        this.shortcut_pressed.clear();
                                        this.shortcut_capture_modifiers = [false; 4];
                                        this.shortcut_capture_value = this.value("shortcut", cx);
                                    }
                                    this.shortcut_capturing = true;
                                    this.shortcut_focus.focus(window, cx);
                                    cx.notify();
                                }))))
                        .when(shared, |element| element.child(if conflict {
                            self.t("This key is already used in the same dimension.", "同一维度已使用此快捷键，请更换按键。")
                        } else {
                            self.t("One press toggles matching labels in the open panes.", "按一次会切换已打开维度中共用此快捷键的标签。")
                        }))))
                .child(dialog_field(self.t("Sort order", "排序顺序"), Input::new(&self.inputs["order"]).aria_label(self.t("Sort order", "排序顺序")).min_h(rems(36. / 16.))))
                .child(dialog_row()
                    .child(dialog_action("save-rule").disabled(self.rule_saving.is_some() || conflict || name_too_long).primary().label(self.t("Save tag", "保存标签")).on_click(cx.listener(|this,_,window,cx| {
                        if this.shortcut_capturing { this.finish_shortcut_capture(window, cx); }
                        else { this.save_rule_draft(cx); }
                    })))
                    .child(dialog_action("child-rule").label(self.t("Add child", "添加子标签")).disabled(self.rule["id"]==0).on_click(cx.listener(|this,_,window,cx|{
                        this.edit_rule(json!({"id":0,"tree":this.rule["tree"],"parent":this.rule["id"],"name":"","shortcut":null,"order":0,"ignoreShortMedia":null}),window,cx);
                    }))))
                .child(dialog_action("delete-rule").label(self.t("Delete tag and children…", "删除标签及子标签…")).disabled(self.rule["id"]==0).on_click(cx.listener(|this,_,_,cx|{
                    this.confirm=Some((this.t("Delete this tag and its children, including media assignments?", "删除此标签、子标签及对应素材标记？").into(),json!({"type":"delete_rule","id":this.rule["id"],"expectedRevision":this.rule_context["state"]["rulesRevision"]}),this.rule_context.clone()));this.panel=Some(Panel::Confirm);cx.notify();
                })));
        }
        dialog_body()
            .child(self.t("Focus a dimension pane to use its shortcuts. Shared shortcuts toggle matching labels in open panes. App commands use Ctrl/Command.", "激活维度面板以使用其快捷键。共用快捷键会切换已打开面板中的对应标签。应用操作使用 Ctrl/Command。"))
            .child(dialog_row().gap_2()
                .child(Input::new(&self.inputs["dimension"]).aria_label(self.t("Dimension name", "维度名称")).min_h(rems(36. / 16.)).flex_1())
                .child(dialog_action("save-dimension").label(if self.editing_dimension.is_some() { self.t("Save dimension", "保存维度") } else { self.t("Add dimension", "添加维度") }).on_click(cx.listener(|this, _, window, cx| {
                    let name = this.value("dimension", cx);
                    let id = this.editing_dimension.as_ref().map(|(id, _)| id.as_str());
                    let context = this.editing_dimension.as_ref().map(|(_, context)| context).unwrap_or(&this.snapshot);
                    let state = &context["state"];
                    let order = state["dimensions"].as_array().into_iter().flatten().find(|d| d["id"].as_str() == id).and_then(|d| d["order"].as_u64()).unwrap_or_else(|| state["dimensions"].as_array().map_or(0, Vec::len) as u64);
                    match this.host.command(json!({"type":"save_dimension","id":id,"name":name,"order":order,"expectedRevision":state["rulesRevision"]}), context) {
                        Ok(()) => { this.editing_dimension = None; this.set_value("dimension", "", window, cx); }
                        Err(error) => this.error = Some(error),
                    }
                    cx.notify();
                })))
                .child(dialog_action("new-dimension").label(self.t("New", "新建")).on_click(cx.listener(|this, _, window, cx| { this.editing_dimension = None; this.set_value("dimension", "", window, cx); cx.notify(); }))))
            .child(div().h_flex().when(compact, |row| row.flex_col()).items_start().gap_6().child(list).child(editor.when(compact, |editor| editor.w_full())))
            .child(dialog_row()
                .child(self.dialog_file_button("import-preset",self.t("Import tag preset…", "导入标签预设…"),"importPreset",cx))
                .child(self.dialog_file_button("export-preset",self.t("Export tag preset…", "导出标签预设…"),"exportPreset",cx))
                .child(dialog_action("merge-tags").disabled(!self.has_duplicate_rules()).small().label(self.t("Merge duplicate tags…", "合并重复标签…")).on_click(cx.listener(|this,_,_,cx|{
                    this.confirm=Some((this.t("Merge duplicate sibling tags and preserve their media assignments?", "合并同级重复标签并保留素材标记？").into(),json!({"type":"merge_duplicate_rules","expectedRevision":this.state()["rulesRevision"]}),this.snapshot.clone()));this.panel=Some(Panel::Confirm);cx.notify();
                }))))
            .child(self.t("Presets contain dimensions, labels and their shortcuts.","预设包含维度、标签与对应快捷键。"))
    }

    pub(super) fn finish_shortcut_capture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shortcut_capturing {
            return;
        }
        self.shortcut_capturing = false;
        self.shortcut_pressed.clear();
        self.shortcut_capture_modifiers = [false; 4];
        self.set_value("shortcut", self.shortcut_capture_value.clone(), window, cx);
        let shortcut = self.value("shortcut", cx);
        let changed = self.rule["id"] == 0
            || self.rule["shortcut"].as_str().unwrap_or("") != shortcut
            || self.rule["name"].as_str().unwrap_or("") != self.value("name", cx).trim()
            || !rule_order_matches(&self.rule["order"], &self.value("order", cx));
        if self.rule.is_object() && changed {
            self.save_rule_draft(cx);
        }
        cx.notify();
    }

    fn save_rule_draft(&mut self, cx: &mut Context<Self>) {
        if self.rule_saving.is_some() || !self.rule.is_object() {
            return;
        }
        let mut rule = self.rule.clone();
        let name = self.value("name", cx);
        if name.trim().is_empty() || name.trim().len() > folder::tagging::MAX_TAG_NAME_BYTES {
            return;
        }
        rule["name"] = json!(name.trim());
        let shortcut = self.value("shortcut", cx);
        if !shortcut.is_empty() {
            if let Err(error) = folder::tagging::validate_shortcut(&shortcut) {
                self.error = Some(error);
                cx.notify();
                return;
            }
            if folder::tagging::is_reserved_shortcut(&shortcut)
                || self.state()["rules"].as_array().is_some_and(|rules| {
                    rules.iter().any(|other| {
                        other["id"] != rule["id"]
                            && other["tree"] == rule["tree"]
                            && other["shortcut"] == shortcut
                    })
                })
            {
                return;
            }
        }
        rule["shortcut"] = if shortcut.is_empty() {
            Value::Null
        } else {
            json!(shortcut)
        };
        let Ok(order) = self.value("order", cx).parse::<u32>() else {
            self.error = Some(
                self.t("Enter a whole-number sort order.", "排序顺序须为整数。")
                    .into(),
            );
            cx.notify();
            return;
        };
        rule["order"] = json!(order);
        if let Err(error) = self.host.command(json!({"type":"save_rule","rule":rule,"expectedRevision":self.rule_context["state"]["rulesRevision"]}), &self.rule_context) {
            self.error = Some(error);
        } else {
            self.rule_saving = Some(rule);
        }
        cx.notify();
    }

    pub(super) fn edit_rule(&mut self, rule: Value, window: &mut Window, cx: &mut Context<Self>) {
        self.shortcut_capturing = false;
        self.shortcut_pressed.clear();
        self.shortcut_capture_modifiers = [false; 4];
        self.shortcut_capture_value.clear();
        for (key, value) in [
            ("name", rule["name"].as_str().unwrap_or("").to_owned()),
            (
                "shortcut",
                rule["shortcut"].as_str().unwrap_or("").to_owned(),
            ),
            ("order", rule["order"].to_string()),
        ] {
            self.set_value(key, value, window, cx);
        }
        self.rule_parent_open = false;
        self.rule = rule;
        self.rule_context = self.snapshot.clone();
        cx.notify();
    }

    fn confirmation(&self, cx: &Context<Self>) -> impl IntoElement {
        dialog_body()
            .child(
                self.confirm
                    .as_ref()
                    .map(|(message, _, _)| message.clone())
                    .unwrap_or_default(),
            )
            .child(
                dialog_row()
                    .child(
                        dialog_action("confirm")
                            .primary()
                            .label(self.t("Confirm", "确认"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some((_, command, snapshot)) = this.confirm.take()
                                    && let Err(error) = this.host.command(command, &snapshot)
                                {
                                    this.error = Some(error);
                                }
                                this.panel = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        dialog_action("cancel")
                            .label(self.t("Cancel", "取消"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm = None;
                                this.panel = None;
                                cx.notify();
                            })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::rule_order_matches;
    use serde_json::json;

    #[test]
    fn shortcut_capture_compares_sort_order_as_a_rule_number() {
        let saved = json!(7);
        assert!(rule_order_matches(&saved, "7"));
        assert!(rule_order_matches(&saved, "007"));
        assert!(!rule_order_matches(&saved, "8"));
        assert!(rule_order_matches(&json!(u32::MAX), "4294967295"));
        for invalid in ["", "-1", "7.5", "4294967296"] {
            assert!(!rule_order_matches(&json!(0), invalid), "{invalid}");
        }
    }
}
