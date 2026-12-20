//! One owner guide, with the same media setup controls available from Settings.
use super::*;
use dialogs::{dialog_action, dialog_row};
use gpui_component::input::{Textarea, TextareaState};
use gpui_component_assets::IconName as Symbol;

#[derive(Default)]
pub(super) struct Setup {
    started: bool,
    checked: bool,
    details: bool,
    copied: Option<&'static str>,
    log: Option<Entity<TextareaState>>,
}

impl Setup {
    // A check may finish before the first rendered frame, or after a quick
    // Skip. Never replace an open dialog or repeat a warning already shown.
    pub(super) fn prompt(&mut self, state: &Value, active: Option<Panel>) -> Option<Panel> {
        if !self.started && active.is_none() {
            self.started = true;
            if state["onboardingComplete"] == false {
                self.checked = state["mediaTools"]["checking"] == false;
                return Some(Panel::Guide);
            }
        }
        if state["mediaTools"]["checking"] == true {
            self.checked = false;
            self.copied = None;
        } else if !self.checked && matches!(active, None | Some(Panel::Guide | Panel::Tools)) {
            self.checked = true;
            if active.is_none() && state["mediaTools"]["error"].is_string() {
                return Some(Panel::Tools);
            }
        }
        None
    }

    pub(super) fn dismiss(&mut self) {
        self.details = false;
        self.copied = None;
    }

    pub(super) fn update_log(&mut self, log: &Value, window: &mut Window, cx: &mut App) {
        self.dismiss();
        self.log = log.as_str().map(|text| {
            cx.new(|cx| {
                let mut editor = TextareaState::new(window, cx).soft_wrap(true);
                editor.set_value(text.to_owned(), window, cx);
                editor
            })
        });
    }
}

fn website(id: &'static str, label: &'static str, url: &'static str) -> Button {
    dialog_action(id)
        .small()
        .label(label)
        .icon(Symbol::ExternalLink)
        .on_click(move |_, _, cx| cx.open_url(url))
}

impl Desktop {
    pub(super) fn guide_start(&self, cx: &Context<Self>) -> Button {
        let choose = self.state()["projectRoot"].is_null();
        dialog_action("guide-start")
            .primary()
            .label(if choose {
                self.t("Choose project folder…", "选择项目文件夹…")
            } else {
                self.t("Get started", "开始使用")
            })
            .disabled(self.native_dialog_pending || self.state()["organizing"] == true)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.close_panel();
                if choose {
                    this.dialog("chooseProject", false);
                }
                cx.notify();
            }))
    }

    pub(super) fn setup_content(&self, cx: &Context<Self>) -> Div {
        let mut content = div().v_flex().min_w_0().gap_4().px_1().py_1();
        let tools = &self.state()["mediaTools"];
        if self.panel == Some(Panel::Guide) {
            for (icon, heading, help) in [
                (
                    Symbol::FolderOpen,
                    self.t("Open a media folder", "打开素材文件夹"),
                    self.t(
                        "Browse photos and videos while keeping the originals in place.",
                        "浏览照片和视频，原文件保留在原处。",
                    ),
                ),
                (
                    Symbol::CirclePlay,
                    self.t("Review your footage", "查看素材"),
                    self.t(
                        "Select a video in Preview. Press Space to play or pause.",
                        "在“预览”中选择视频，按空格键播放或暂停。",
                    ),
                ),
                (
                    Symbol::Tags,
                    self.t("Organize with tags", "用标签分类"),
                    self.t(
                        "Create tags in Tag Settings, then drag videos onto them in Video Map.",
                        "在“标签设置”中创建标签，再到“视频地图”将视频拖到标签上。",
                    ),
                ),
            ] {
                content = content.child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_3()
                        .flex_none()
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(rems(2.5))
                                .rounded_lg()
                                .bg(ui_color("welcome-icon-background", cx))
                                .text_color(cx.theme().link)
                                .child(Icon::new(icon).size(rems(1.25))),
                        )
                        .child(
                            div()
                                .v_flex()
                                .min_w_0()
                                .flex_1()
                                .gap_1()
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(heading))
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(help),
                                ),
                        ),
                );
            }
        }
        let checking = tools["checking"] == true;
        let missing = !checking && tools["error"].is_string();
        let busy = checking
            || self.native_dialog_pending
            || self.state()["organizing"] == true
            || self.state()["exporting"] == true;
        let status = tools["installStatus"].as_str();
        if missing && status == Some("configuration") {
            return content.child(div().v_flex().gap_2().p_4().rounded_lg().bg(cx.theme().secondary)
                .child(self.t(
                    "Folder DIT couldn’t read the FFmpeg settings and left them unchanged. Repair media-tools.json or check FOLDER_MEDIA_TOOLS_CONFIG, then click Recheck.",
                    "无法读取 FFmpeg 配置。原文件已保留，请修复 media-tools.json 或检查 FOLDER_MEDIA_TOOLS_CONFIG 后重新检测。"))
                .child(div().text_sm().text_color(cx.theme().danger).child(tools["error"].as_str().unwrap_or_default().to_owned()))
                .child(dialog_row().child(self.command_button("check-tools", self.t("Recheck", "重新检测"), json!({"type":"check_media_tools"}), cx).disabled(busy).min_h(rems(2.)))));
        }
        let retry = matches!(status, Some("failed" | "support"));
        let (symbol, color, text) = if checking {
            (
                Symbol::LoaderCircle,
                cx.theme().link,
                match status {
                    Some("installing") => self.t("Installing FFmpeg…", "正在安装 FFmpeg…"),
                    Some("retrying") => self.t(
                        "Updating package information and retrying…",
                        "正在更新软件包信息并重试安装…",
                    ),
                    _ => self.t("Checking FFmpeg…", "正在检查 FFmpeg…"),
                },
            )
        } else if missing {
            (
                Symbol::TriangleAlert,
                cx.theme().warning,
                if retry {
                    self.t("FFmpeg still needs attention", "FFmpeg 仍不可用")
                } else {
                    self.t(
                        "Set up FFmpeg for video preview, audio and export",
                        "请配置 FFmpeg 以预览视频、播放音频和导出片段",
                    )
                },
            )
        } else {
            (
                Symbol::CircleCheck,
                cx.theme().success,
                self.t("FFmpeg is ready", "FFmpeg 已就绪"),
            )
        };
        let mut body = div()
            .v_flex()
            .flex_none()
            .min_w_0()
            .text_sm()
            .p_4()
            .gap_2()
            .rounded_lg()
            .bg(cx.theme().secondary)
            .child(
                div()
                    .id("tool-status")
                    .role(Role::Status)
                    .aria_live(accesskit::Live::Polite)
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color)
                    .child(Icon::new(symbol).size(rems(1.15)))
                    .child(text),
            );
        if missing {
            if status == Some("support")
                && let Some(editor) = &self.setup.log
            {
                body = body.child(self.t(
                    "Please share the error log with the developer to help trace the problem. Remove private details before copying. Nothing is sent automatically.",
                    "请将错误日志提供给开发者以便排查。复制前请删除隐私信息，应用不会自动发送日志。"))
                    .child(Textarea::new(editor).aria_label(self.t("Error log", "错误日志")).h(rems(7.)))
                    .child(dialog_row().child(self.copy_setup("copy-log", self.t("Copy error log", "复制错误日志"), cx)));
            }
            body = body.child(self.install_options(tools, retry, busy, cx));
        }
        if !checking && (missing || self.panel == Some(Panel::Tools)) {
            body = body
                .child(self.t(
                    "Already installed? Choose ffmpeg in the folder containing ffprobe and ffplay.",
                    "已安装？请选择与 ffprobe 和 ffplay 位于同一目录的 ffmpeg。",
                ))
                .child(
                    dialog_row()
                        .gap_2()
                        .child(
                            self.command_button(
                                "check-tools",
                                self.t("Recheck", "重新检测"),
                                json!({"type":"check_media_tools"}),
                                cx,
                            )
                            .disabled(busy)
                            .min_h(rems(2.)),
                        )
                        .child(
                            self.dialog_button(
                                "choose-tools",
                                self.t("Choose ffmpeg…", "选择 ffmpeg…"),
                                "chooseMediaTools",
                                cx,
                            )
                            .disabled(busy)
                            .min_h(rems(2.)),
                        )
                        .when(missing, |row| {
                            row.child(website(
                                "ffmpeg-url",
                                self.t("FFmpeg downloads", "FFmpeg 官方下载页"),
                                "https://ffmpeg.org/download.html",
                            ))
                        }),
                );
        }
        if missing && status != Some("support") {
            body = body.child(
                dialog_row().child(
                    Button::new("tools-details")
                        .small()
                        .ghost()
                        .label(if self.setup.details {
                            self.t("Hide details", "隐藏详情")
                        } else {
                            self.t("Show details", "查看详情")
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.setup.details = !this.setup.details;
                            cx.notify();
                        })),
                ),
            );
            if self.setup.details {
                body = body.child(
                    tools["installLog"]
                        .as_str()
                        .or(tools["error"].as_str())
                        .unwrap_or_default()
                        .to_owned(),
                );
            }
        }
        content.child(body)
    }

    fn copy_setup(&self, id: &'static str, label: &'static str, cx: &Context<Self>) -> Button {
        dialog_action(id)
            .small()
            .label(if id == "copy-command" && self.setup.copied == Some(id) {
                self.t("Copied", "已复制")
            } else {
                label
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                let value = if id == "copy-log" {
                    this.setup
                        .log
                        .as_ref()
                        .map(|input| input.read(cx).value().to_string())
                } else {
                    this.state()["mediaTools"]["installCommand"]
                        .as_str()
                        .map(str::to_owned)
                };
                if let Some(text) = value {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    this.setup.copied = Some(id);
                    cx.notify();
                }
            }))
    }

    fn install_options(&self, tools: &Value, retry: bool, busy: bool, cx: &Context<Self>) -> Div {
        let mut content = div().v_flex().gap_2().min_w_0();
        let Some(command) = tools["installCommand"].as_str() else {
            return self.manager_help(tools);
        };
        let manager = tools["packageManager"].as_str();
        let mut actions = dialog_row().gap_2();
        if manager == Some("port") {
            if retry {
                content = content.child(self.t(
                    "Run sudo port selfupdate in Terminal, then try the install command again.",
                    "请在终端运行 sudo port selfupdate，再重试安装命令。",
                ));
            }
            content = content.child(self.t(
                "Run this MacPorts command in Terminal, then click Recheck.",
                "在终端运行以下 MacPorts 命令，再点击“重新检测”。",
            ));
        } else {
            let label = match (manager, retry) {
                (Some("brew"), false) => self.t("Install with Homebrew", "使用 Homebrew 安装"),
                (Some("brew"), true) => self.t("Update Homebrew & retry", "更新 Homebrew 并重试"),
                (_, false) => self.t("Install with WinGet", "使用 WinGet 安装"),
                (_, true) => self.t("Refresh WinGet source & retry", "刷新 WinGet 源并重试"),
            };
            if retry {
                content = content.child(if manager == Some("brew") {
                    self.t(
                        "Retry runs brew update before installing FFmpeg again.",
                        "重试会先运行 brew update，再安装 FFmpeg。",
                    )
                } else {
                    self.t(
                        "Retry refreshes the WinGet package source before installing FFmpeg again.",
                        "重试会先刷新 WinGet 软件包源，再安装 FFmpeg。",
                    )
                });
            }
            actions = actions.child(
                self.command_button(
                    "install-tools",
                    label,
                    json!({"type":"install_media_tools","retry":retry}),
                    cx,
                )
                .primary()
                .min_h(rems(2.))
                .px_3()
                .disabled(busy),
            );
        }
        content
            .child(
                div()
                    .bg(cx.theme().background)
                    .rounded_md()
                    .p_2()
                    .child(command.to_owned()),
            )
            .child(actions.child(self.copy_setup(
                "copy-command",
                self.t("Copy command", "复制命令"),
                cx,
            )))
    }

    fn manager_help(&self, tools: &Value) -> Div {
        let mut content = div().v_flex().gap_2();
        if tools["platform"] == "macos" {
            return content
                .child(self.t(
                    "Install Homebrew or MacPorts first, then click Recheck to set up FFmpeg.",
                    "请先安装 Homebrew 或 MacPorts，再点击“重新检测”来配置 FFmpeg。",
                ))
                .child(
                    dialog_row()
                        .child(website(
                            "brew-url",
                            self.t("Get Homebrew", "安装 Homebrew"),
                            "https://brew.sh/",
                        ))
                        .child(website(
                            "port-url",
                            self.t("Get MacPorts", "安装 MacPorts"),
                            "https://www.macports.org/install.php",
                        )),
                );
        }
        if tools["platform"] == "windows" {
            let build = tools["windowsBuild"].as_u64();
            if build.is_none_or(|number| number < 17763) {
                let instruction = if build.is_some() {
                    self.t("Upgrade Windows first. WinGet needs Windows 10 version 1809 (build 17763) or newer. After upgrading, reopen Folder DIT and click Recheck.",
                        "请先升级 Windows。WinGet 需要 Windows 10 1809（内部版本 17763）或更新版本。升级后重新打开 Folder DIT 并点击“重新检测”。")
                } else {
                    self.t("Check your Windows version with winver. If it predates Windows 10 version 1809 (build 17763), upgrade Windows before installing WinGet.",
                        "请运行 winver 检查系统版本。若低于 Windows 10 1809（内部版本 17763），请先升级 Windows，再安装 WinGet。")
                };
                content = content.child(instruction).child(dialog_row().child(website(
                    "windows-url",
                    self.t("Upgrade Windows", "升级 Windows"),
                    "https://www.microsoft.com/software-download/windows11",
                )));
                if build.is_some() {
                    return content;
                }
            }
            return content
                .child(self.t(
                    "Install or update Microsoft App Installer to get WinGet, then click Recheck.",
                    "请先安装或更新微软的“应用安装程序”以获取 WinGet，再点击“重新检测”。",
                ))
                .child(dialog_row().child(website(
                    "winget-url",
                    self.t("Get App Installer", "获取应用安装程序"),
                    "https://apps.microsoft.com/detail/9nblggh4nns1",
                )));
        }
        content.child(self.t(
            "Install FFmpeg with your system package manager, then click Recheck.",
            "使用系统包管理器安装 FFmpeg，再点击“重新检测”。",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{Panel, Setup};
    use serde_json::json;

    #[test]
    fn guide_handles_first_check_without_duplicating_or_losing_a_late_prompt() {
        let mut setup = Setup::default();
        let pending = json!({"onboardingComplete":false, "mediaTools":{"checking":true}});
        let failure =
            json!({"onboardingComplete":true, "mediaTools":{"checking":false,"error":"missing"}});
        assert!(matches!(setup.prompt(&pending, None), Some(Panel::Guide)));
        assert!(setup.prompt(&failure, Some(Panel::Settings)).is_none());
        assert!(matches!(setup.prompt(&failure, None), Some(Panel::Tools)));
        assert!(setup.prompt(&failure, None).is_none());

        let mut visible = Setup::default();
        assert!(matches!(visible.prompt(&pending, None), Some(Panel::Guide)));
        assert!(visible.prompt(&failure, Some(Panel::Guide)).is_none());
        assert!(visible.prompt(&failure, None).is_none());
        let mut returning = Setup::default();
        assert!(matches!(
            returning.prompt(&failure, None),
            Some(Panel::Tools)
        ));
    }
}
