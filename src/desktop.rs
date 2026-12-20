//! GPUI host view. Domain actions use the same session as the guest website.
mod classification;
mod colors;
mod dialogs;
mod icons;
mod menus;
mod panels;
mod search;
mod setup;
use search::SearchCompletionView;
pub(crate) mod video_map;
mod workspace;

use crate::browser::native::NativeHost;
use colors::{ChoiceButton, ui_color};
use gpui::{prelude::*, *};
use gpui_component::{
    button::*,
    input::{Input, InputEvent, InputState},
    slider::{Slider, SliderEvent, SliderState},
    *,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Clone, Copy, PartialEq)]
enum Panel {
    Layout,
    Settings,
    Sharing,
    Confirm,
    Video,
    Guide,
    Tools,
    Proxy,
    Organize,
}

#[derive(Clone, Copy, PartialEq)]
enum WorkspacePage {
    Tags,
    Preview,
    Map,
}

struct Desktop {
    host: NativeHost,
    snapshot: Value,
    preview: Option<Arc<RenderImage>>,
    thumbnails: HashMap<usize, Arc<RenderImage>>,
    requested: HashSet<usize>,
    inputs: HashMap<&'static str, Entity<InputState>>,
    timeline_bounds: Bounds<Pixels>,
    preview_width: panels::PreviewWidth,
    timeline_gesture: Option<panels::ScrubGesture>,
    scrub_sequence: u64,
    scrub_seconds: Option<f64>,
    subscriptions: Vec<Subscription>,
    task: Option<Task<()>>,
    focus: FocusHandle,
    dialog_focus: FocusHandle,
    dialog_return: Option<FocusHandle>,
    had_modal: bool,
    page: WorkspacePage,
    page_focus: [FocusHandle; 3],
    map_view: Option<Entity<video_map::VideoMapView>>,
    panel: Option<Panel>,
    setup: setup::Setup,
    confirm: Option<(String, Value, Value)>,
    rule: Value,
    classification: classification::Classification,
    classification_focus: FocusHandle,
    label_sequence: u64,
    editing_dimension: Option<(String, Value)>,
    rule_context: Value,
    error: Option<String>,
    filter_baseline: Option<String>,
    search_synced: String,
    pending_search: Option<(String, Value)>,
    search_completion: search::CompletionState,
    thumbnail_order: VecDeque<usize>,
    initialized: bool,
    range_open: bool,
    theme_mode: String,
    ui_scale: f32,
    english: bool,
    menu: Option<&'static str>,
    volume_slider: Entity<SliderState>,
    volume_focus: FocusHandle,
    volume_save_due: Option<std::time::Instant>,
    pending_volume: Option<u8>,
    #[cfg(target_os = "macos")]
    platform_menu_state: Option<(bool, [bool; 5], WorkspacePage)>,
    layout_epoch: u64,
    preset: usize,
    visible: [bool; 5],
    metadata_open: bool,
    tree_collapsed: HashSet<String>,
    strip_scroll: ScrollHandle,
    library_scroll: VirtualListScrollHandle,
    date_context: Value,
    date_synced: String,
    date_dirty: bool,
    pending_date: Option<String>,
    pending_idle: Option<u64>,
    video_draft: Value,
    video_context: Value,
    rule_saving: Option<Value>,
    rule_parent_open: bool,
    shortcut_capturing: bool,
    shortcut_focus: FocusHandle,
    shortcut_pressed: HashSet<String>,
    shortcut_capture_modifiers: [bool; 4],
    shortcut_capture_value: String,
    shortcut_pending: Option<String>,
    shortcut_triggered: bool,
    precise_open: bool,
    last_appearance: Option<WindowAppearance>,
    preview_identity: Option<(u64, usize)>,
    modal_guard: bool,
    native_dialog_pending: bool,
    viewport: Option<gpui::Size<Pixels>>,
    workspace_size: Option<gpui::Size<Pixels>>,
    row_fractions: Option<[f32; 3]>,
    column_fractions: [Option<f32>; 2],
}

actions!(folder_desktop, [Quit]);

fn quit(cx: &mut App) {
    video_map::request_quit(cx);
}

fn date_save_matches(pending: &Option<String>, current: &str, command: &Value) -> bool {
    pending.as_deref() == Some(current) && command["value"].as_str() == Some(current)
}

fn shortcut_command(
    state: &Value,
    panes: &classification::Classification,
    key: &Keystroke,
) -> Option<Value> {
    if key.key.len() != 1 || !key.key.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return None;
    }
    let mut shortcut = String::new();
    for (pressed, prefix) in [
        (key.modifiers.control, "Ctrl+"),
        (key.modifiers.alt, "Alt+"),
        (key.modifiers.shift, "Shift+"),
        (key.modifiers.platform, "Cmd+"),
    ] {
        if pressed {
            shortcut.push_str(prefix);
        }
    }
    shortcut.push_str(&key.key.to_ascii_uppercase());
    shortcut_command_value(state, panes, &shortcut)
}

fn shortcut_command_value(
    state: &Value,
    panes: &classification::Classification,
    shortcut: &str,
) -> Option<Value> {
    if folder::tagging::is_reserved_shortcut(shortcut) {
        return Some(json!({"type":"shortcut","key":shortcut}));
    }
    let rules: Vec<_> = state["rules"]
        .as_array()?
        .iter()
        .filter(|rule| {
            rule["shortcut"] == shortcut
                && rule["tree"]
                    .as_str()
                    .is_some_and(|tree| !panes.hidden.contains(tree))
        })
        .collect();
    if !rules
        .iter()
        .any(|rule| rule["tree"] == panes.shortcut_tree(shortcut))
    {
        return None;
    }
    let ids = rules
        .iter()
        .filter_map(|rule| rule["id"].as_u64())
        .collect::<Vec<_>>();
    match ids.as_slice() {
        [] => None,
        [id] => Some(json!({"type":"apply_tag","id":id,"toggle":true})),
        _ => Some(json!({"type":"apply_tags","ids":ids,"toggle":true})),
    }
}

pub(crate) fn run(project: Option<PathBuf>) -> Result<(), String> {
    let host = NativeHost::start(project)?;
    let startup_error = Arc::new(Mutex::new(None));
    let error_slot = Arc::clone(&startup_error);
    gpui_platform::application()
        .with_assets(icons::DesktopAssets)
        .run(move |cx| {
            gpui_component::init(cx);
            {
                cx.set_quit_mode(QuitMode::Explicit);
                video_map::install_cleanup(cx);
            }
            cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
            cx.on_action(|_: &Quit, cx| quit(cx));
            menus::init_platform_menus(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    quit(cx);
                }
            })
            .detach();
            let bounds = Bounds::centered(None, size(px(1320.), px(860.)), cx);
            let result = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(960.), px(640.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Folder DIT".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                move |window, cx| {
                    let view = cx.new(|cx| Desktop::new(host, window, cx));
                    cx.new(|cx| Root::new(view, window, cx))
                },
            );
            if let Err(error) = result {
                *error_slot.lock().unwrap() = Some(format!("Cannot open Folder DIT: {error}"));
                quit(cx);
            }
            cx.activate(true);
        });
    crate::controller::video_map::shutdown();
    startup_error.lock().unwrap().take().map_or(Ok(()), Err)
}

impl Desktop {
    fn new(host: NativeHost, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let inputs = [
            "search",
            "time",
            "date",
            "name",
            "shortcut",
            "order",
            "idle",
            "dimension",
        ]
        .into_iter()
        .map(|key| (key, cx.new(|cx| InputState::new(window, cx))))
        .collect::<HashMap<_, _>>();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut view = Self {
            host,
            snapshot: Value::Null,
            preview: None,
            thumbnails: HashMap::new(),
            requested: HashSet::new(),
            inputs,
            timeline_bounds: Bounds::default(),
            preview_width: panels::PreviewWidth::default(),
            timeline_gesture: None,
            scrub_sequence: 0,
            scrub_seconds: None,
            subscriptions: Vec::new(),
            task: None,
            focus,
            dialog_focus: cx.focus_handle(),
            dialog_return: None,
            had_modal: false,
            page: WorkspacePage::Preview,
            page_focus: [cx.focus_handle(), cx.focus_handle(), cx.focus_handle()],
            map_view: None,
            panel: None,
            setup: setup::Setup::default(),
            confirm: None,
            rule: Value::Null,
            classification: classification::Classification::default(),
            classification_focus: cx.focus_handle(),
            label_sequence: 0,
            editing_dimension: None,
            rule_context: Value::Null,
            error: None,
            filter_baseline: None,
            search_synced: String::new(),
            pending_search: None,
            search_completion: search::CompletionState::default(),
            thumbnail_order: VecDeque::new(),
            initialized: false,
            range_open: false,
            ui_scale: 1.,
            theme_mode: String::new(),
            english: true,
            menu: None,
            volume_slider: cx.new(|_| {
                SliderState::new()
                    .min(0.)
                    .max(100.)
                    .step(1.)
                    .default_value(50.)
            }),
            volume_focus: cx.focus_handle().tab_stop(true),
            volume_save_due: None,
            pending_volume: None,
            #[cfg(target_os = "macos")]
            platform_menu_state: None,
            layout_epoch: 0,
            preset: 0,
            visible: [true; 5],
            metadata_open: false,
            tree_collapsed: HashSet::new(),
            strip_scroll: ScrollHandle::new(),
            library_scroll: VirtualListScrollHandle::new(),
            date_context: Value::Null,
            date_synced: String::new(),
            date_dirty: false,
            pending_date: None,
            pending_idle: None,
            video_draft: Value::Null,
            video_context: Value::Null,
            rule_saving: None,
            rule_parent_open: false,
            shortcut_capturing: false,
            shortcut_focus: cx.focus_handle().tab_stop(true),
            shortcut_pressed: HashSet::new(),
            shortcut_capture_modifiers: [false; 4],
            shortcut_capture_value: String::new(),
            shortcut_pending: None,
            shortcut_triggered: false,
            precise_open: false,
            last_appearance: None,
            preview_identity: None,
            modal_guard: false,
            native_dialog_pending: false,
            viewport: None,
            workspace_size: None,
            row_fractions: None,
            column_fractions: [None, None],
        };
        view.subscriptions
            .push(cx.subscribe(&view.volume_slider, |this, _, event, cx| {
                match event {
                    SliderEvent::Change(_) => {
                        // The thumb and percentage track every move. Avoid restarting
                        // the audio process for each intermediate pointer position.
                        this.volume_save_due =
                            Some(std::time::Instant::now() + Duration::from_millis(150));
                    }
                    SliderEvent::Release(_) => this.commit_preview_volume(cx),
                }
                cx.notify();
            }));
        view.subscriptions.push(
            cx.on_blur(&view.shortcut_focus, window, |this, window, cx| {
                this.finish_shortcut_capture(window, cx);
            }),
        );
        for key in ["search", "time", "date", "idle", "name"] {
            view.subscriptions.push(cx.subscribe_in(
                &view.inputs[key],
                window,
                move |this, _, event, window, cx| {
                    match (key, event) {
                        ("search", InputEvent::Change) => {
                            if this.filter_baseline.is_none()
                                && this.value("search", cx) != this.search_synced
                            {
                                this.filter_baseline =
                                    this.state()["filterRevision"].as_str().map(str::to_owned);
                            }
                            this.refresh_search_completion(window, cx);
                        }
                        ("search", InputEvent::Focus) => {
                            this.refresh_search_completion(window, cx);
                        }
                        ("search", InputEvent::Blur) => this.dismiss_search_completion(cx),
                        ("search", InputEvent::PressEnter { .. }) => {
                            if !this.search_is_composing(window, cx) {
                                this.search(cx);
                            }
                        }
                        ("time", InputEvent::PressEnter { .. }) => {
                            if let Ok(seconds) = this.value("time", cx).parse::<f64>() {
                                this.seek(seconds);
                            }
                        }
                        ("date", InputEvent::Change) => {
                            if !this.date_dirty && this.value("date", cx) != this.date_synced {
                                this.date_context = this.snapshot.clone();
                                this.date_dirty = true;
                            }
                        }
                        ("date", InputEvent::PressEnter { .. }) => this.save_date(cx),
                        ("idle", InputEvent::PressEnter { .. } | InputEvent::Blur) => {
                            if let Ok(seconds) = this.value("idle", cx).parse::<u64>()
                                && this.state()["preferences"]["idleSeconds"] != seconds
                                && this.pending_idle != Some(seconds)
                                && this.send(json!({"type":"idle_delay","seconds":seconds}))
                            {
                                this.pending_idle = Some(seconds);
                            }
                        }
                        _ => {}
                    }
                    cx.notify();
                },
            ));
        }
        view.task = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                if this
                    .update_in(cx, |this, window, cx| this.poll(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
        view
    }

    fn state(&self) -> &Value {
        &self.snapshot["state"]
    }
    fn switch_page(&mut self, page: WorkspacePage, window: &mut Window, cx: &mut Context<Self>) {
        if self.native_dialog_pending
            || self.panel.is_some()
            || self.state()["organizing"] == true
            || !self.state()["projectRoot"].is_string()
        {
            return;
        }
        if page == WorkspacePage::Map && self.map_view.is_none() {
            let Some(client) = self.host.client() else {
                return;
            };
            match video_map::project_page(window, cx, self.english, client) {
                Ok(map) => self.map_view = Some(map),
                Err(error) => {
                    self.error = Some(error);
                    cx.notify();
                    return;
                }
            }
        }
        if page != WorkspacePage::Tags {
            self.finish_shortcut_capture(window, cx);
        }
        if page == WorkspacePage::Map
            && self.page != page
            && !self.send(json!({"type":"pause_preview"}))
        {
            cx.notify();
            return;
        }
        self.page = page;
        self.menu = None;
        self.timeline_gesture = None;
        self.scrub_seconds = None;
        self.dismiss_search_completion(cx);
        if let Some(map) = &self.map_view {
            map.update(cx, |map, cx| {
                map.set_active(page == WorkspacePage::Map, window, cx)
            });
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn page_tabs(&self, cx: &Context<Self>) -> impl IntoElement {
        let enabled = self.state()["projectRoot"].is_string()
            && self.state()["organizing"] != true
            && !self.native_dialog_pending
            && self.panel.is_none();
        div()
            .id("workspace-pages")
            .role(Role::TabList)
            .aria_label(self.t("Workspace pages", "工作区页面"))
            .h_flex()
            .justify_center()
            .flex_none()
            .min_h(rems(44. / 16.))
            .gap_1()
            .border_t_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .children(
                [
                    (
                        WorkspacePage::Tags,
                        "workspace-tab-tags",
                        self.t("Tag Settings", "标签设置"),
                    ),
                    (
                        WorkspacePage::Preview,
                        "workspace-tab-preview",
                        self.t("Preview", "预览"),
                    ),
                    (
                        WorkspacePage::Map,
                        "workspace-tab-map",
                        self.t("Video Map", "视频地图"),
                    ),
                ]
                .into_iter()
                .enumerate()
                .map(|(index, (page, id, title))| {
                    div()
                        .id(id)
                        .role(Role::Tab)
                        .aria_label(title)
                        .aria_selected(self.page == page)
                        .when(enabled, |tab| {
                            tab.track_focus(
                                &self.page_focus[index].clone().tab_stop(self.page == page),
                            )
                        })
                        .h_flex()
                        .justify_center()
                        .min_w(rems(112. / 16.))
                        .min_h(rems(32. / 16.))
                        .px_4()
                        .rounded_md()
                        .border_b_2()
                        .border_color(if self.page == page {
                            cx.theme().ring
                        } else {
                            cx.theme().transparent
                        })
                        .cursor_pointer()
                        .text_color(if self.page == page {
                            cx.theme().primary
                        } else {
                            cx.theme().muted_foreground
                        })
                        .when(self.page == page, |tab| {
                            tab.bg(cx.theme().accent).font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(!enabled, |tab| tab.opacity(0.5))
                        .when(enabled && self.page != page, |tab| {
                            tab.hover(|style| style.bg(cx.theme().secondary_hover))
                        })
                        .focus_visible(|style| style.border_color(cx.theme().ring).border_2())
                        .child(title)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if enabled {
                                this.switch_page(page, window, cx);
                                this.page_focus[index].focus(window, cx);
                            }
                        }))
                        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                            if !enabled || event.is_held || event.keystroke.modifiers.modified() {
                                return;
                            }
                            let next = match event.keystroke.key.as_str() {
                                "left" => (index + 2) % 3,
                                "right" => (index + 1) % 3,
                                "home" => 0,
                                "end" => 2,
                                _ => return,
                            };
                            this.switch_page(
                                [
                                    WorkspacePage::Tags,
                                    WorkspacePage::Preview,
                                    WorkspacePage::Map,
                                ][next],
                                window,
                                cx,
                            );
                            this.page_focus[next].focus(window, cx);
                            window.prevent_default();
                            cx.stop_propagation();
                        }))
                }),
            )
    }

    fn t(&self, english: &'static str, chinese: &'static str) -> &'static str {
        if self.english { english } else { chinese }
    }

    fn display_error(&self, error: &str) -> String {
        if self.english && error == "标签规则已更新，请重新加载" {
            "Tag rules changed. Select the tag again to reload it before saving or deleting.".into()
        } else {
            error.to_owned()
        }
    }
    fn value(&self, key: &str, cx: &App) -> String {
        self.inputs[key].read(cx).value().to_string()
    }
    fn set_value(
        &self,
        key: &str,
        value: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let value: SharedString = value.into();
        self.inputs[key].update(cx, |input, cx| input.set_value(value, window, cx));
    }
    fn send(&mut self, command: Value) -> bool {
        if let Err(error) = self.host.command(command, &self.snapshot) {
            self.error = Some(error);
            return false;
        }
        true
    }
    fn dialog(&mut self, name: &str, use_project: bool) {
        let language = if self.english {
            folder::appearance::Language::English
        } else {
            folder::appearance::Language::SimplifiedChinese
        };
        if let Err(error) = self
            .host
            .dialog(name, use_project, &self.snapshot, language)
        {
            self.error = Some(error);
        }
    }
    fn selected(&self) -> Option<&Value> {
        let index = self.state()["selected"].as_u64()? as usize;
        self.state()["items"]
            .as_array()?
            .iter()
            .find(|item| item["index"] == index)
    }
    fn tape(&self) -> bool {
        self.state()["preferences"]["playbackMode"] == "source_tape"
    }
    fn timeline_duration(&self) -> f64 {
        if self.tape() {
            self.state()["sourceTape"]["duration"].as_f64()
        } else {
            self.state()["preview"]["duration"].as_f64()
        }
        .unwrap_or(0.)
    }
    fn seek(&mut self, seconds: f64) {
        if self.tape() {
            self.send(json!({"type":"source_tape_seek","seconds":seconds,"revision":self.state()["sourceTape"]["revision"]}));
        } else {
            self.send(json!({"type":"seek","seconds":seconds}));
        }
    }
    fn command_button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        command: Value,
        cx: &Context<Self>,
    ) -> Button {
        Button::new(id)
            .small()
            .text_size(rems(12. / 16.))
            .label(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.send(command.clone());
                cx.notify();
            }))
    }
    fn dialog_button(
        &self,
        id: &'static str,
        label: &'static str,
        name: &'static str,
        cx: &Context<Self>,
    ) -> Button {
        Button::new(id)
            .small()
            .text_size(rems(12. / 16.))
            .label(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.dialog(name, false);
                cx.notify();
            }))
    }
    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.host.stopped() {
            quit(cx);
            return;
        }
        if self
            .volume_save_due
            .is_some_and(|due| std::time::Instant::now() >= due)
        {
            self.commit_preview_volume(cx);
        }
        if !self.native_dialog_pending
            && let Some(dialog) = self.host.next_dialog()
        {
            self.native_dialog_pending = true;
            cx.spawn_in(window, async move |this, cx| {
                let (dialog, ready) = cx
                    .background_executor()
                    .spawn(async move { dialog.prepare() })
                    .await;
                let selected = ready.and_then(|()| {
                    let picker = this
                        .update_in(cx, |_, window, _| rfd::FileDialog::new().set_parent(window))
                        .map_err(|_| "应用已关闭".to_string())?;
                    // Release GPUI's app/window/entity borrows before entering
                    // the OS modal loop. It synchronously messages its owner.
                    dialog.pick(picker)
                });
                cx.background_executor()
                    .spawn(async move {
                        dialog.finish(selected);
                    })
                    .await;
                let _ = this.update_in(cx, |this, _, cx| {
                    this.native_dialog_pending = false;
                    this.modal_guard = false;
                    cx.notify();
                });
            })
            .detach();
        }
        let update = self.host.take_update();
        let mut changed = update.error.is_some() || !update.images.is_empty();
        for command in &update.completed {
            if command["type"] == "preview_volume"
                && self
                    .pending_volume
                    .is_some_and(|volume| command["volume"] == volume)
            {
                self.pending_volume = None;
            }
            if command["type"] == "manual_date"
                && date_save_matches(&self.pending_date, &self.value("date", cx), command)
            {
                self.date_dirty = false;
                self.pending_date = None;
            }
            if command["type"] == "filters"
                && self.pending_search.as_ref().is_some_and(|(text, pending)| {
                    *text == self.value("search", cx) && pending == command
                })
            {
                self.filter_baseline = None;
                self.pending_search = None;
            }
        }
        if let Some(error) = update.error {
            self.pending_volume = None;
            self.rule_saving = None;
            self.pending_idle = None;
            self.error = Some(error);
        }
        if let Some(snapshot) = update.snapshot.filter(|snapshot| {
            snapshot["stateRevision"] != self.snapshot["stateRevision"]
                || snapshot["session"] != self.snapshot["session"]
        }) {
            changed = true;
            let filters_changed =
                self.state()["filterRevision"] != snapshot["state"]["filterRevision"];
            let rules_changed = self.state()["rulesRevision"] != snapshot["state"]["rulesRevision"];
            let old_identity = (
                self.state()["projectGeneration"].clone(),
                self.state()["selected"].clone(),
            );
            let generation_changed =
                self.state()["projectGeneration"] != snapshot["state"]["projectGeneration"];
            if generation_changed
                || self.state()["sourceTape"]["revision"]
                    != snapshot["state"]["sourceTape"]["revision"]
            {
                self.timeline_gesture = None;
                self.scrub_seconds = None;
            }
            if self.state()["mediaTools"]["installLog"]
                != snapshot["state"]["mediaTools"]["installLog"]
            {
                self.setup
                    .update_log(&snapshot["state"]["mediaTools"]["installLog"], window, cx);
            }
            self.snapshot = snapshot;
            if generation_changed
                && self.page == WorkspacePage::Map
                && self.state()["selected"].is_u64()
            {
                self.send(json!({"type":"pause_preview"}));
            }
            if let Some(volume) = self.state()["previewAudio"]["volume"].as_u64() {
                if self.pending_volume == Some(volume as u8) {
                    self.pending_volume = None;
                }
                if self.volume_save_due.is_none()
                    && self.pending_volume.is_none()
                    && self.volume_slider.read(cx).value().end() != volume as f32
                {
                    self.volume_slider
                        .update(cx, |slider, cx| slider.set_value(volume as f32, window, cx));
                }
            }
            let selection_changed =
                generation_changed || old_identity.1 != self.state()["selected"];
            if generation_changed {
                self.classification = classification::Classification::default();
            }
            if rules_changed || selection_changed {
                self.reset_classification(selection_changed);
                self.shortcut_pressed.clear();
                self.shortcut_pending = None;
                self.shortcut_triggered = false;
            }
            if generation_changed || rules_changed {
                self.classification.pane_focus = self.state()["dimensions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|d| d["id"].as_str())
                    .map(|id| (id.to_owned(), cx.focus_handle().tab_stop(true)))
                    .collect();
            }
            if self
                .pending_idle
                .is_some_and(|seconds| self.state()["preferences"]["idleSeconds"] == seconds)
            {
                self.pending_idle = None;
            }
            if generation_changed {
                self.filter_baseline = None;
                self.search_completion.reset();
            }
            if (filters_changed || generation_changed) && self.filter_baseline.is_none() {
                self.search_synced = crate::search_query::format(&self.state()["filters"]);
                self.set_value("search", self.search_synced.clone(), window, cx);
            }
            if generation_changed {
                self.thumbnails.clear();
                self.thumbnail_order.clear();
                self.requested.clear();
                self.tree_collapsed.clear();
                self.rule = Value::Null;
                self.editing_dimension = None;
                self.set_value("dimension", "", window, cx);
                // Global setup survives a rescan from a successful tool check.
                if !matches!(self.panel, Some(Panel::Guide | Panel::Tools)) {
                    self.panel = None;
                }
                self.filter_baseline = None;
                self.pending_search = None;
            }
            if old_identity
                != (
                    self.state()["projectGeneration"].clone(),
                    self.state()["selected"].clone(),
                )
            {
                if self.preview_identity
                    != self.state()["projectGeneration"]
                        .as_u64()
                        .zip(self.state()["selected"].as_u64().map(|v| v as usize))
                {
                    self.preview = None;
                }
                self.date_dirty = false;
                self.pending_date = None;
                self.reveal_selection(window, cx);
            }
            if !self.date_dirty {
                self.date_synced = self
                    .selected()
                    .and_then(|item| item["manualDate"].as_str())
                    .unwrap_or("")
                    .to_owned();
                if self.value("date", cx) != self.date_synced {
                    self.set_value("date", self.date_synced.clone(), window, cx);
                }
                self.date_context = self.snapshot.clone();
            }
            let language = self.state()["appearance"]["language"]
                .as_str()
                .unwrap_or("auto");
            let previous_english = self.english;
            self.english = language == "en"
                || (language == "auto"
                    && !sys_locale::get_locale()
                        .unwrap_or_default()
                        .to_lowercase()
                        .starts_with("zh"));
            if previous_english != self.english {
                self.update_placeholders(window, cx);
                if let Some(map) = &self.map_view {
                    map.update(cx, |map, cx| map.set_language(self.english, window, cx));
                }
            }
            let mode = self.state()["appearance"]["mode"]
                .as_str()
                .unwrap_or("auto")
                .to_owned();
            if mode != self.theme_mode {
                match mode.as_str() {
                    "dark" => Theme::change(ThemeMode::Dark, Some(window), cx),
                    "light" => Theme::change(ThemeMode::Light, Some(window), cx),
                    _ => Theme::sync_system_appearance(Some(window), cx),
                };
                self.theme_mode = mode;
                workspace::apply_theme(cx, self.ui_scale);
            }
            if !self.initialized && self.state().is_object() {
                self.initialized = true;
                self.update_placeholders(window, cx);
                if self.state()["appearance"]["fullscreen"] == true && !window.is_fullscreen() {
                    window.toggle_fullscreen();
                }
            }
        }
        if self.initialized && !self.native_dialog_pending && self.menu.is_none() {
            let state = &self.snapshot["state"];
            if let Some(panel) = self.setup.prompt(state, self.panel) {
                self.open_panel(panel, window, cx);
            } else if changed
                && self.panel.is_none()
                && state["proxyLocationNeeded"] == true
                && state["mediaTools"]["checking"] != true
            {
                self.panel = Some(Panel::Proxy);
            }
        }
        changed |= self.finish_classification(update.completed_label, window, cx);
        for command in &update.completed {
            if matches!(
                command["type"].as_str(),
                Some("import_preset" | "merge_duplicate_rules")
            ) {
                // Only acknowledged mutations invalidate the draft; picker cancellation
                // and failed imports leave the user's edits intact.
                self.rule = Value::Null;
                self.rule_context = Value::Null;
                self.rule_saving = None;
                self.rule_parent_open = false;
                changed = true;
            }
            if command["type"] == "save_rule" && self.rule_saving.is_some() {
                let saved = &command["rule"];
                let rule = self.state()["rules"]
                    .as_array()
                    .and_then(|rules| {
                        rules.iter().find(|r| {
                            r["tree"] == saved["tree"]
                                && r["parent"] == saved["parent"]
                                && r["name"].as_str().map(str::trim)
                                    == saved["name"].as_str().map(str::trim)
                        })
                    })
                    .cloned();
                self.rule_saving = None;
                if let Some(rule) = rule {
                    self.edit_rule(rule, window, cx);
                }
            }
        }
        if self.theme_mode == "auto" && self.last_appearance != Some(window.appearance()) {
            Theme::sync_system_appearance(Some(window), cx);
            workspace::apply_theme(cx, self.ui_scale);
            changed = true;
        }
        self.last_appearance = Some(window.appearance());
        for frame in update.images {
            if self.state()["projectGeneration"] != frame.generation {
                continue;
            }
            let image = frame
                .pixels
                .map(|pixels| Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])));
            if frame.preview {
                if self.state()["selected"] == frame.index {
                    self.preview_identity = Some((frame.generation, frame.index));
                    self.preview = image;
                }
            } else if let Some(image) = image {
                self.thumbnails.insert(frame.index, image);
                self.thumbnail_order.retain(|index| *index != frame.index);
                self.thumbnail_order.push_back(frame.index);
                while self.thumbnail_order.len() > 128 {
                    if let Some(old) = self.thumbnail_order.pop_front() {
                        self.thumbnails.remove(&old);
                        self.requested.remove(&old);
                    }
                }
            }
        }
        if self.visible[2] {
            let first = (-self.strip_scroll.offset().x.as_f32() / self.strip_item_stride())
                .floor()
                .max(0.) as usize;
            let count = (self.strip_scroll.bounds().size.width.as_f32() / self.strip_item_stride())
                .ceil()
                .max(1.) as usize
                + 2;
            self.request_thumbnails(self.visible_indices().into_iter().skip(first).take(count));
        }
        let modal = self.panel.is_some();
        if !self.native_dialog_pending
            && modal != self.modal_guard
            && self.send(json!({"type":"dialog","open":modal}))
        {
            self.modal_guard = modal;
        }
        if !self.native_dialog_pending {
            self.preview_scrub(false);
        }
        if !self.native_dialog_pending
            && self.visible[0]
            && self.initialized
            && let Some(width) = self.preview_width.pending(std::time::Instant::now())
            && self.send(json!({"type":"preview_width", "width":width}))
        {
            self.preview_width.sent(width);
        }
        changed |= self.refresh_search_completion(window, cx);
        if changed {
            cx.notify();
        }
    }
    fn search(&mut self, cx: &App) {
        self.dismiss_search_completion(cx);
        let text = self.value("search", cx);
        let mut command = match crate::search_query::parse(&text) {
            Ok(command) => command,
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };
        command["type"] = json!("filters");
        command["expectedRevision"] = self
            .filter_baseline
            .as_ref()
            .map(|value| json!(value))
            .unwrap_or_else(|| self.state()["filterRevision"].clone());
        self.pending_search = Some((text, command.clone()));
        self.send(command);
    }
    fn shortcuts_blocked(&self, window: &Window, cx: &App) -> bool {
        self.native_dialog_pending
            || self.page != WorkspacePage::Preview
            || self.panel.is_some()
            || self.menu.is_some()
            || self
                .inputs
                .values()
                .any(|input| input.read(cx).focus_handle(cx).is_focused(window))
    }

    fn keyboard(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if self.page == WorkspacePage::Tags && self.shortcut_capturing {
            window.prevent_default();
            if matches!(key.key.as_str(), "escape" | "backspace" | "delete") {
                self.shortcut_capture_value.clear();
                self.shortcut_pressed.clear();
                self.shortcut_capture_modifiers = [false; 4];
            } else {
                for (stored, pressed) in self.shortcut_capture_modifiers.iter_mut().zip([
                    key.modifiers.control,
                    key.modifiers.alt,
                    key.modifiers.shift,
                    key.modifiers.platform,
                ]) {
                    *stored |= pressed;
                }
                if !event.is_held
                    && key.key.len() == 1
                    && key.key.bytes().all(|byte| byte.is_ascii_alphanumeric())
                {
                    let mut shortcut = String::new();
                    for (pressed, prefix) in [
                        (self.shortcut_capture_modifiers[0], "Ctrl+"),
                        (self.shortcut_capture_modifiers[1], "Alt+"),
                        (self.shortcut_capture_modifiers[2], "Shift+"),
                        (self.shortcut_capture_modifiers[3], "Cmd+"),
                    ] {
                        if pressed {
                            shortcut.push_str(prefix);
                        }
                    }
                    self.shortcut_pressed.insert(key.key.to_ascii_uppercase());
                    let mut ordinary = self.shortcut_pressed.iter().cloned().collect::<Vec<_>>();
                    ordinary.sort();
                    shortcut.push_str(&ordinary.join("+"));
                    if shortcut.len() > 32 {
                        self.shortcut_pressed.remove(&key.key.to_ascii_uppercase());
                    } else {
                        self.shortcut_capture_value = shortcut;
                    }
                }
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if key.key == "escape" {
            window.prevent_default();
            cx.stop_propagation();
            if event.is_held {
                return;
            }
            self.timeline_gesture = None;
            self.scrub_seconds = None;
            cx.notify();
            if self.panel.is_some() || self.menu.is_some() {
                if self.menu.is_some() {
                    self.focus.focus(window, cx);
                }
                self.close_panel();
                self.menu = None;
                cx.notify();
            } else if window.is_fullscreen() {
                window.toggle_fullscreen();
            }
            return;
        }
        if self.shortcuts_blocked(window, cx) {
            self.shortcut_pressed.clear();
            self.shortcut_pending = None;
            return;
        }
        let plain = !key.modifiers.control
            && !key.modifiers.alt
            && !key.modifiers.platform
            && !key.modifiers.shift;
        if self.volume_focus.is_focused(window) {
            if plain {
                let delta = match key.key.as_str() {
                    "left" | "down" => -1.,
                    "right" | "up" => 1.,
                    "pageup" => 10.,
                    "pagedown" => -10.,
                    "home" => -100.,
                    "end" => 100.,
                    _ => return,
                };
                self.volume_slider
                    .update(cx, |slider, cx| slider.step_thumb(false, delta, window, cx));
                window.prevent_default();
                cx.stop_propagation();
            }
            return;
        }
        if !event.is_held
            && key.key.len() == 1
            && key.key.bytes().all(|c| c.is_ascii_alphanumeric())
        {
            self.shortcut_pressed.insert(key.key.to_ascii_uppercase());
            if self.shortcut_pressed.len() <= 16 {
                let mut keys = self.shortcut_pressed.iter().cloned().collect::<Vec<_>>();
                keys.sort();
                let mut candidate = String::new();
                for (pressed, prefix) in [
                    (key.modifiers.control, "Ctrl+"),
                    (key.modifiers.alt, "Alt+"),
                    (key.modifiers.shift, "Shift+"),
                    (key.modifiers.platform, "Cmd+"),
                ] {
                    if pressed {
                        candidate.push_str(prefix);
                    }
                }
                candidate.push_str(&keys.join("+"));
                let mut active = self.state()["rules"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|rule| rule["tree"] == self.classification.active)
                    .filter_map(|rule| rule["shortcut"].as_str())
                    .collect::<Vec<_>>();
                if let Some((key, _)) = &self.classification.repeat {
                    active.push(key.as_str());
                }
                let longer = active.iter().any(|shortcut| {
                    folder::tagging::shortcut_is_chord_prefix(&candidate, shortcut)
                });
                let exact = active.contains(&candidate.as_str());
                if !folder::tagging::is_reserved_shortcut(&candidate)
                    && (longer || (keys.len() > 1 && exact))
                {
                    window.prevent_default();
                    cx.stop_propagation();
                    if !self.shortcut_triggered {
                        if longer {
                            self.shortcut_pending = exact.then_some(candidate);
                        } else if let Some(command) =
                            shortcut_command_value(self.state(), &self.classification, &candidate)
                        {
                            self.shortcut_pending = None;
                            self.shortcut_triggered = true;
                            self.dispatch_shortcut(command);
                        }
                    }
                    return;
                }
            }
        }
        let command = match key.key.as_str() {
            "space"
                if plain
                    && !event.is_held
                    && self.focus.is_focused(window)
                    && panels::playback_available(self.state()) =>
            {
                json!({"type":"toggle_playback"})
            }
            "left" | "right"
                if plain
                    && self.state()["preview"]["playing"] != true
                    && self
                        .selected()
                        .is_some_and(|item| item["mediaType"] == "video") =>
            {
                json!({"type":"step","forward":key.key=="right"})
            }
            "up" | "down" if plain => json!({"type":"navigate","forward":key.key=="down"}),
            _ if !event.is_held => {
                let Some(command) = shortcut_command(self.state(), &self.classification, key)
                else {
                    return;
                };
                command
            }
            _ => return,
        };
        self.dispatch_shortcut(command);
        cx.stop_propagation();
    }

    fn key_up(&mut self, event: &KeyUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke.key;
        if key.len() != 1 || !key.bytes().all(|c| c.is_ascii_alphanumeric()) {
            return;
        }
        if self.shortcut_capturing {
            return;
        }
        if self.shortcuts_blocked(window, cx) || self.volume_focus.is_focused(window) {
            self.shortcut_pressed.clear();
            self.shortcut_pending = None;
            self.shortcut_triggered = false;
            return;
        }
        let key = key.to_ascii_uppercase();
        if !self.shortcut_pressed.remove(&key) {
            return;
        }
        if !self.shortcut_triggered
            && let Some(pending) = self.shortcut_pending.take()
            && let Some(command) =
                shortcut_command_value(self.state(), &self.classification, &pending)
        {
            self.dispatch_shortcut(command);
        }
        if self.shortcut_pressed.is_empty() {
            self.shortcut_triggered = false;
        }
    }
}

impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let modal = self.panel.is_some();
        if modal && !self.had_modal {
            self.dialog_return = window.focused(cx);
            self.dialog_focus.focus(window, cx);
        } else if !modal && self.had_modal {
            self.dialog_return
                .take()
                .unwrap_or_else(|| self.focus.clone())
                .focus(window, cx);
        }
        self.had_modal = modal;
        self.sync_platform_menus(cx);
        if self.viewport != Some(window.viewport_size()) {
            self.viewport = Some(window.viewport_size());
            self.layout_epoch += 1;
        }
        let content = if self.page == WorkspacePage::Tags {
            Some(self.rules_workspace(cx).into_any_element())
        } else if self.page == WorkspacePage::Map {
            self.map_view
                .as_ref()
                .map(|map| map.clone().into_any_element())
        } else {
            None
        }
        .unwrap_or_else(|| self.workspace(window, cx).into_any_element());
        let workspace_entity = cx.entity();
        let mut root = div()
            .id("workspace")
            .relative()
            .v_flex()
            .size_full()
            .overflow_hidden()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .text_size(rems(13. / 16.))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::keyboard))
            .on_key_up(cx.listener(Self::key_up))
            .when(self.panel.is_none(), |root| {
                root.on_action(cx.listener(Self::on_menu_command))
            })
            .child(self.toolbar(window, cx))
            .when(
                self.has_duplicate_rules() && self.page != WorkspacePage::Tags,
                |root| {
                    root.child(
                        div()
                            .h_flex()
                            .flex_none()
                            .px_3()
                            .py_1()
                            .gap_3()
                            .child(self.t("This project has duplicate tags", "项目中存在重复标签"))
                            .child(
                                Button::new("review-duplicates")
                                    .small()
                                    .label(self.t("Review and merge", "查看并合并"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.switch_page(WorkspacePage::Tags, window, cx)
                                    })),
                            ),
                    )
                },
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(content)
                    .child(
                        canvas(
                            move |bounds, window, cx| {
                                if workspace_entity.read(cx).workspace_size != Some(bounds.size) {
                                    workspace_entity.update(cx, |this, _| {
                                        this.workspace_size = Some(bounds.size);
                                        this.layout_epoch += 1;
                                    });
                                    window.defer(cx, move |_, cx| {
                                        workspace_entity.update(cx, |_, cx| cx.notify());
                                    });
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    ),
            )
            .child(self.page_tabs(cx))
            .child(
                div()
                    .h_flex()
                    .flex_none()
                    .id("workspace-status")
                    .role(Role::Status)
                    .aria_live(accesskit::Live::Polite)
                    .min_h(rems(24. / 16.))
                    .px_3()
                    .gap_2()
                    .items_center()
                    .justify_between()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .text_size(rems(10. / 16.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(self.state()["message"].as_str().unwrap_or("").to_owned()),
                    )
                    .when(self.state()["organizing"] == true, |bar| {
                        bar.child(
                            self.command_button(
                                "status-cancel-organization",
                                self.t("Cancel organization", "取消整理"),
                                json!({"type":"cancel_organization"}),
                                cx,
                            )
                            .danger()
                            .min_h(rems(24. / 16.))
                            .flex_none(),
                        )
                    })
                    .when(self.state()["exporting"] == true, |bar| {
                        bar.child(
                            self.command_button(
                                "status-cancel-export",
                                self.t("Cancel export", "取消导出"),
                                json!({"type":"cancel_export"}),
                                cx,
                            )
                            .danger()
                            .min_h(rems(24. / 16.))
                            .flex_none(),
                        )
                    })
                    .child(
                        div().min_w_0().truncate().child(
                            self.state()["proxyStatus"]
                                .as_str()
                                .unwrap_or("")
                                .to_owned(),
                        ),
                    ),
            );
        if let Some(error) = &self.error {
            root = root.child(
                div()
                    .h_flex()
                    .flex_none()
                    .p_2()
                    .gap_2()
                    .id("workspace-error")
                    .role(Role::Alert)
                    .aria_live(accesskit::Live::Assertive)
                    .bg(cx.theme().danger)
                    .text_color(cx.theme().danger_foreground)
                    .child(self.display_error(error))
                    .child(
                        Button::new("dismiss")
                            .accessibility_label(self.t("Dismiss error", "关闭错误提示"))
                            .small()
                            .label("×")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.error = None;
                                cx.notify();
                            })),
                    ),
            );
        }
        if let Some(popup) = self.search_popup(cx) {
            root = root.child(popup);
        }
        if self.menu.is_some() {
            root = root.child(self.menu_overlay(window, cx));
        }
        div()
            .size_full()
            .relative()
            .child(root.role(Role::Group).aria_hidden(modal))
            .when(modal, |container| container.child(self.overlay(window, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::{classification::Classification, shortcut_command, shortcut_command_value};

    fn panes(tree: &str) -> Classification {
        Classification {
            active: tree.into(),
            ..Default::default()
        }
    }
    use gpui::Keystroke;
    use serde_json::{Value, json};

    #[test]
    fn label_letters_are_scoped_and_app_letters_require_primary_modifier() {
        let state = json!({"rules":[
            {"id":1,"tree":"dimension:1","shortcut":"A"},
            {"id":2,"tree":"dimension:2","shortcut":"A"},
            {"id":3,"tree":"dimension:1","shortcut":"R"},
            {"id":4,"tree":"dimension:1","shortcut":"I"}
        ]});
        for dimension in ["dimension:1", "dimension:2"] {
            assert_eq!(
                shortcut_command(&state, &panes(dimension), &Keystroke::parse("a").unwrap()),
                Some(json!({"type":"apply_tags","ids":[1,2],"toggle":true}))
            );
        }
        for letter in ["r", "d", "i", "o"] {
            assert!(
                shortcut_command(
                    &state,
                    &panes("dimension:2"),
                    &Keystroke::parse(letter).unwrap()
                )
                .is_none()
            );
        }
        for (key, shortcut) in [
            ("ctrl-r", "Ctrl+R"),
            ("cmd-r", "Cmd+R"),
            ("ctrl-d", "Ctrl+D"),
            ("cmd-d", "Cmd+D"),
            ("ctrl-i", "Ctrl+I"),
            ("cmd-i", "Cmd+I"),
            ("ctrl-o", "Ctrl+O"),
            ("cmd-o", "Cmd+O"),
        ] {
            assert_eq!(
                shortcut_command(
                    &state,
                    &panes("dimension:2"),
                    &Keystroke::parse(key).unwrap()
                ),
                Some(json!({"type":"shortcut","key":shortcut}))
            );
        }
        assert_eq!(
            shortcut_command(
                &state,
                &panes("dimension:1"),
                &Keystroke::parse("i").unwrap()
            ),
            Some(json!({"type":"apply_tag","id":4,"toggle":true}))
        );
    }

    #[test]
    fn unbound_keystrokes_leave_the_shared_session_untouched() {
        let mut state = json!({"rules":[
            {"id":5,"tree":"category","shortcut":"N"}, {"id":6,"tree":"category","shortcut":"Ctrl+Alt+Shift+Cmd+1"}
        ]});
        for key in ["q", "ctrl-q", "shift-n", "/", "left"] {
            assert!(
                shortcut_command(&state, &panes("category"), &Keystroke::parse(key).unwrap())
                    .is_none()
            );
        }
        for (key, id) in [("n", 5), ("ctrl-alt-shift-cmd-1", 6)] {
            assert_eq!(
                shortcut_command(&state, &panes("category"), &Keystroke::parse(key).unwrap()),
                Some(json!({"type":"apply_tag","id":id,"toggle":true}))
            );
        }
        state["rules"] = json!([]);
        assert!(
            shortcut_command(&state, &panes("category"), &Keystroke::parse("n").unwrap()).is_none()
        );
        assert!(
            shortcut_command(
                &Value::Null,
                &panes("category"),
                &Keystroke::parse("q").unwrap()
            )
            .is_none()
        );
    }

    #[test]
    fn simultaneous_keys_resolve_shared_labels_only_from_the_active_dimension() {
        let state = json!({"rules":[
            {"id":11,"tree":"category","shortcut":"A+B"},
            {"id":12,"tree":"shot","shortcut":"A+B"},
            {"id":13,"tree":"category","shortcut":"Ctrl+A+B"}
        ]});
        assert_eq!(
            shortcut_command_value(&state, &panes("category"), "A+B"),
            Some(json!({"type":"apply_tags","ids":[11,12],"toggle":true}))
        );
        assert_eq!(
            shortcut_command_value(&state, &panes("category"), "Ctrl+A+B"),
            Some(json!({"type":"apply_tag","id":13,"toggle":true}))
        );
        assert!(shortcut_command_value(&state, &panes("dimension:3"), "A+B").is_none());
    }
    #[test]
    fn advance_skips_filled_hidden_and_empty_panes_and_keeps_last_shortcut_available() {
        let state = json!({"dimensions":[{"id":"category"},{"id":"shot"},{"id":"dimension:3"},{"id":"dimension:4"}],
            "rules":[{"id":1,"tree":"category","shortcut":"A"},{"id":2,"tree":"shot","shortcut":"A"},{"id":3,"tree":"dimension:4","shortcut":"B"}]});
        let mut layout = panes("category");
        layout.hidden.insert("shot".into());
        let item = json!({"assignments":{"category":[1]}});
        assert_eq!(
            layout
                .next_unmarked(&state, Some(&item), Some("category"))
                .as_deref(),
            Some("dimension:4")
        );
        layout.active = "dimension:4".into();
        assert!(shortcut_command_value(&state, &layout, "A").is_none());
        layout.repeat = Some(("A".into(), "category".into()));
        assert_eq!(
            shortcut_command_value(&state, &layout, "A"),
            Some(json!({"type":"apply_tag","id":1,"toggle":true}))
        );
        let done = json!({"assignments":{"category":[1],"dimension:4":[3]}});
        assert!(
            layout
                .next_unmarked(&state, Some(&done), Some("dimension:4"))
                .is_none()
        );
    }
}
