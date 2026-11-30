//! Native Video Map workspace page, also used by the isolated demo window.
mod search;
use super::colors::{ChoiceButton, ui_color};
use super::search::{CompletionState, SearchCompletionView};
#[cfg(feature = "video-map-prototype")]
use super::{Quit, icons::DesktopAssets, workspace::apply_theme};
use crate::controller::video_map::{MapDragSource, VideoMapController};
use folder::video_map::{Change, MapNode, NodeKind, Snapshot};
use gpui::{prelude::*, *};
use gpui_component::{
    button::*,
    input::{Input, InputEvent, InputState},
    *,
};
use search::MapSearch;
use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

#[cfg(feature = "video-map-prototype")]
use std::sync::{Arc, Mutex};

const CARD_WIDTH: f32 = 164.;
const CARD_HEIGHT: f32 = 48.;
const COLUMN: f32 = 204.;
const ROW: f32 = 64.;
const DEFAULT_ZOOM: f32 = 0.85;
static QUIT_REQUESTED: AtomicBool = AtomicBool::new(false);
static QUITTING: AtomicBool = AtomicBool::new(false);

enum MapCommand {
    Loading,
    Idle,
    Pending,
    Edit(Change),
}

impl MapCommand {
    fn pending(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    /// Only a successful command acknowledgement may clear an input draft.
    fn accept(&mut self, result: Option<Result<(), String>>) -> Result<Option<Change>, String> {
        let Some(result) = result else {
            if matches!(self, Self::Loading) {
                *self = Self::Idle;
            }
            return Ok(None);
        };
        let previous = std::mem::replace(self, Self::Idle);
        result?;
        Ok(match previous {
            Self::Edit(change) => Some(change),
            _ => None,
        })
    }
}

#[derive(Clone)]
struct DraggedVideo {
    source: MapDragSource,
    epoch: u64,
    title: String,
}

impl Render for DraggedVideo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1()
            .rounded_md()
            .bg(cx.theme().accent)
            .border_1()
            .border_color(cx.theme().primary)
            .child(self.title.clone())
    }
}

#[derive(Default)]
struct MapPan {
    offset: Point<Pixels>,
    drag: Option<(Point<Pixels>, Point<Pixels>)>,
    suppress_click: bool,
}

impl MapPan {
    fn begin(&mut self, position: Point<Pixels>) {
        self.drag = Some((position, self.offset));
        self.suppress_click = false;
    }

    fn move_to(&mut self, position: Point<Pixels>) -> bool {
        let Some((start, origin)) = self.drag else {
            return false;
        };
        let delta = position - start;
        let x = f32::from(delta.x);
        let y = f32::from(delta.y);
        if !self.suppress_click && x * x + y * y < 16. {
            return false;
        }
        self.suppress_click = true;
        self.offset = origin + delta;
        true
    }

    fn finish(&mut self) -> bool {
        // Keep suppression through mouse-up, when GPUI dispatches node clicks.
        self.drag.take().is_some()
    }

    fn dragging(&self) -> bool {
        self.drag.is_some() && self.suppress_click
    }
}

/// GPUI's native quit timeout is shorter than an engine checkpoint. Finish
/// graph workers asynchronously before asking the platform to terminate.
pub(super) fn request_quit(cx: &mut App) {
    if QUITTING.swap(true, Ordering::AcqRel) {
        return;
    }
    let cleanup = cx.background_executor().spawn(async {
        crate::controller::video_map::shutdown();
    });
    cx.spawn(async move |cx| {
        cleanup.await;
        cx.update(|cx| cx.quit());
    })
    .detach();
}

pub(super) fn install_cleanup(cx: &mut App) {
    // Best effort for OS-initiated termination, which bypasses our Quit action.
    cx.on_app_quit(|cx| {
        cx.background_executor().spawn(async {
            crate::controller::video_map::shutdown();
        })
    })
    .detach();
}

#[derive(Clone)]
struct PlacedNode {
    node: MapNode,
    x: f32,
    y: f32,
    parent: Option<usize>,
}

fn project_drop_branch<'a>(
    mut node: &'a PlacedNode,
    nodes: &'a [PlacedNode],
) -> Option<Vec<(String, Option<u64>)>> {
    let mut branch = Vec::new();
    while let NodeKind::Group { dimension, value } = &node.node.kind {
        branch.push((
            dimension.clone(),
            value.as_ref().map(|v| v.parse::<u64>()).transpose().ok()?,
        ));
        node = nodes.get(node.parent?)?;
    }
    branch.reverse();
    Some(branch)
}

fn layout(root: &MapNode, collapsed: &HashSet<String>) -> (Vec<PlacedNode>, f32, f32) {
    fn visit(
        node: &MapNode,
        depth: usize,
        parent: Option<usize>,
        row: &mut usize,
        collapsed: &HashSet<String>,
        result: &mut Vec<PlacedNode>,
    ) -> f32 {
        let index = result.len();
        result.push(PlacedNode {
            node: node.clone(),
            x: 24. + depth as f32 * COLUMN,
            y: 0.,
            parent,
        });
        let y = if node.children.is_empty() || collapsed.contains(&node.key) {
            let y = 24. + *row as f32 * ROW;
            *row += 1;
            y
        } else {
            let positions: Vec<_> = node
                .children
                .iter()
                .map(|child| visit(child, depth + 1, Some(index), row, collapsed, result))
                .collect();
            (positions[0] + positions[positions.len() - 1]) / 2.
        };
        result[index].y = y;
        y
    }
    let mut nodes = Vec::new();
    let mut row = 0;
    visit(root, 0, None, &mut row, collapsed, &mut nodes);
    let width = nodes.iter().map(|n| n.x).fold(0., f32::max) + CARD_WIDTH + 24.;
    let height = row.max(1) as f32 * ROW + 32.;
    (nodes, width, height)
}

#[cfg(feature = "video-map-prototype")]
pub(crate) fn run() -> Result<(), String> {
    ctrlc::set_handler(|| QUIT_REQUESTED.store(true, Ordering::Release))
        .map_err(|e| e.to_string())?;
    let error = Arc::new(Mutex::new(None));
    let error_slot = Arc::clone(&error);
    gpui_platform::application()
        .with_assets(DesktopAssets)
        .run(move |cx| {
            gpui_component::init(cx);
            cx.set_quit_mode(QuitMode::Explicit);
            install_cleanup(cx);
            apply_theme(cx, 1.);
            cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
            cx.on_action(|_: &Quit, cx| request_quit(cx));
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    request_quit(cx);
                }
            })
            .detach();
            let english = !sys_locale::get_locale()
                .unwrap_or_default()
                .to_lowercase()
                .starts_with("zh");
            if let Err(problem) = open(cx, english) {
                *error_slot.lock().unwrap() = Some(problem);
                request_quit(cx);
            }
            cx.activate(true);
        });
    crate::controller::video_map::shutdown();
    error.lock().unwrap().take().map_or(Ok(()), Err)
}

#[cfg(feature = "video-map-prototype")]
pub(super) fn open(cx: &mut App, english: bool) -> Result<(), String> {
    open_controller(cx, english, VideoMapController::start()?)
}

pub(super) fn project_page(
    window: &mut Window,
    cx: &mut App,
    english: bool,
    client: crate::browser::native::NativeClient,
) -> Result<Entity<VideoMapView>, String> {
    if QUITTING.load(Ordering::Acquire) {
        return Err("The application is closing.".into());
    }
    let controller = VideoMapController::start_project(client)?;
    Ok(cx.new(|cx| VideoMapView::new(controller, english, window, cx)))
}

#[cfg(feature = "video-map-prototype")]
fn open_controller(
    cx: &mut App,
    english: bool,
    controller: VideoMapController,
) -> Result<(), String> {
    if QUITTING.load(Ordering::Acquire) {
        return Err("The application is closing.".into());
    }
    let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(1100.), px(660.))),
            titlebar: Some(TitlebarOptions {
                title: Some("Folder DIT · Video Map".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        move |window, cx| {
            let view = cx.new(|cx| VideoMapView::new(controller, english, window, cx));
            let closing_view = view.downgrade();
            window.on_window_should_close(cx, move |_, cx| {
                closing_view
                    .update(cx, |this, cx| {
                        this.closing = true;
                        this.controller.stop();
                        cx.notify();
                        this.controller.is_finished()
                    })
                    .unwrap_or(true)
            });
            cx.new(|cx| Root::new(view, window, cx))
        },
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub(super) struct VideoMapView {
    controller: VideoMapController,
    snapshot: Option<Snapshot>,
    project_state: Option<serde_json::Value>,
    project_generation: Option<u64>,
    tree: Option<MapNode>,
    order: Vec<String>,
    hide_unlabeled: bool,
    search: MapSearch,
    search_input: Entity<InputState>,
    search_completion: CompletionState,
    active: bool,
    search_help: bool,
    show_applied_search: bool,
    fit_after_filter: bool,
    selected: String,
    editing_dimension: String,
    dimension_input: Entity<InputState>,
    value_input: Entity<InputState>,
    collapsed: HashSet<String>,
    pan: MapPan,
    drag_epoch: u64,
    dragging_video: bool,
    zoom: f32,
    ui_scale: f32,
    controls_height: Pixels,
    map_size: gpui::Size<Pixels>,
    node_focus: HashMap<String, (FocusHandle, Subscription)>,
    english: bool,
    command: MapCommand,
    closing: bool,
    error: Option<String>,
    task: Option<Task<()>>,
}

impl VideoMapView {
    pub(super) fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.active = active;
        if !active {
            self.dismiss_search_completion(cx);
            self.cancel_gesture(window, cx);
            cx.notify();
        }
    }

    fn cancel_gesture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drag_epoch = self.drag_epoch.wrapping_add(1);
        self.pan.finish();
        if std::mem::take(&mut self.dragging_video) {
            cx.stop_active_drag(window);
        }
    }

    pub(super) fn set_language(
        &mut self,
        english: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.english = english;
        let dimension_placeholder = self.t("e.g. Athlete, Location", "例如：运动员、地点");
        let value_placeholder = self.t("New value", "新值");
        self.dimension_input.update(cx, |input, cx| {
            input.set_placeholder(dimension_placeholder, window, cx)
        });
        self.value_input.update(cx, |input, cx| {
            input.set_placeholder(value_placeholder, window, cx)
        });
        let search_placeholder = self.t("Search Video Map", "搜索视频地图");
        self.search_input.update(cx, |input, cx| {
            input.set_placeholder(search_placeholder, window, cx)
        });
        cx.notify();
    }

    fn new(
        controller: VideoMapController,
        english: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(if english {
                "Search Video Map"
            } else {
                "搜索视频地图"
            })
        });
        cx.subscribe_in(
            &search_input,
            window,
            |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.search_enter(window, cx),
                InputEvent::Change => {
                    this.sync_applied_hint(cx);
                    if this.refresh_search_completion(window, cx) {
                        cx.notify();
                    }
                }
                InputEvent::Focus => {
                    if this.refresh_search_completion(window, cx) {
                        cx.notify();
                    }
                }
                InputEvent::Blur => {
                    this.dismiss_search_completion(cx);
                    cx.notify();
                }
            },
        )
        .detach();
        let mut view = Self {
            controller,
            snapshot: None,
            project_state: None,
            project_generation: None,
            tree: None,
            order: vec!["day".into(), "sport".into()],
            hide_unlabeled: false,
            search: MapSearch::default(),
            search_input,
            search_completion: CompletionState::default(),
            active: false,
            search_help: false,
            show_applied_search: false,
            fit_after_filter: false,
            selected: "clip01".into(),
            editing_dimension: "sport".into(),
            dimension_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder(if english {
                    "e.g. Athlete, Location"
                } else {
                    "例如：运动员、地点"
                })
            }),
            value_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder(if english {
                    "New value"
                } else {
                    "新值"
                })
            }),
            collapsed: HashSet::new(),
            pan: MapPan::default(),
            drag_epoch: 0,
            dragging_video: false,
            zoom: DEFAULT_ZOOM,
            ui_scale: 1.,
            controls_height: px(64.),
            map_size: gpui::Size::default(),
            node_focus: HashMap::new(),
            english,
            command: MapCommand::Loading,
            closing: false,
            error: None,
            task: None,
        };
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

    fn t(&self, english: &'static str, chinese: &'static str) -> &'static str {
        if self.english { english } else { chinese }
    }

    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.is_window_active() && (self.dragging_video || self.pan.drag.is_some()) {
            self.cancel_gesture(window, cx);
            cx.notify();
        }
        if QUIT_REQUESTED.load(Ordering::Acquire) {
            request_quit(cx);
            return;
        }
        if self.closing {
            if self.controller.is_finished() {
                window.remove_window();
            }
            return;
        }
        loop {
            let update = match self.controller.events.try_recv() {
                Ok(result) => result,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if self.command.pending() {
                        self.command = MapCommand::Idle;
                        self.error = Some(
                            self.t("The graph worker stopped.", "图数据库工作线程已停止。")
                                .into(),
                        );
                        cx.notify();
                    }
                    break;
                }
            };
            let completed = update.command_result.is_some();
            let submitted = self.command.accept(update.command_result);
            match update.snapshot {
                Ok(snapshot) => {
                    self.project_state = update.project;
                    if let Some(envelope) = &self.project_state {
                        let state = &envelope["state"];
                        let generation = state["projectGeneration"].as_u64();
                        if generation != self.project_generation {
                            self.project_generation = generation;
                            self.hide_unlabeled = false;
                            self.search = MapSearch::default();
                            self.search_completion.reset();
                            self.search_help = false;
                            self.show_applied_search = false;
                            self.search_input
                                .update(cx, |input, cx| input.set_value("", window, cx));
                            self.fit_after_filter = false;
                            self.order = snapshot
                                .dimensions
                                .iter()
                                .take(2)
                                .map(|d| d.id.clone())
                                .collect();
                            self.editing_dimension = snapshot
                                .dimensions
                                .first()
                                .map(|d| d.id.clone())
                                .unwrap_or_default();
                            self.collapsed.clear();
                            self.pan = MapPan::default();
                        }
                        self.search
                            .update_revision(state["mapRevision"].as_str().unwrap_or_default());
                        self.selected = state["items"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .find(|v| v["index"] == state["selected"])
                            .map(|v| {
                                v["mediaId"]
                                    .as_u64()
                                    .map(|id| format!("media:{id}"))
                                    .unwrap_or_else(|| format!("index:{}", v["index"]))
                            })
                            .unwrap_or_default();
                    }
                    match &submitted {
                        Ok(Some(Change::AddDimension { name })) => {
                            if let Some(dimension) =
                                snapshot.dimensions.iter().find(|d| d.name == name.trim())
                            {
                                self.editing_dimension = dimension.id.clone();
                            }
                            self.dimension_input
                                .update(cx, |input, cx| input.set_value("", window, cx));
                        }
                        Ok(Some(Change::AddValue { .. })) => {
                            self.value_input
                                .update(cx, |input, cx| input.set_value("", window, cx));
                        }
                        _ => {}
                    }
                    self.snapshot = Some(snapshot);
                    if completed && submitted.is_ok() {
                        self.error = None;
                    }
                    self.rebuild();
                }
                Err(error) => {
                    self.error = Some(error);
                }
            }
            if let Err(error) = submitted {
                self.error = Some(error);
            }
            cx.notify();
        }
        while let Ok(result) = self.controller.searches.try_recv() {
            let Some(refit) = self.search.accept(result, self.project_generation) else {
                continue;
            };
            if refit {
                self.sync_applied_hint(cx);
                self.cancel_gesture(window, cx);
                self.fit_after_filter = true;
                self.error = None;
            }
            self.rebuild();
            cx.notify();
        }
        self.dispatch_search();
        if self.active && self.refresh_search_completion(window, cx) {
            cx.notify();
        }
    }

    fn rebuild(&mut self) {
        if !self.search.applied.is_empty() && self.search.matches.is_none() {
            self.tree = None;
            return;
        }
        if let Some(snapshot) = &self.snapshot {
            match snapshot.project_tree(
                &self.order,
                self.hide_unlabeled,
                self.search.matches.as_ref(),
            ) {
                Ok(tree) => {
                    if (self.hide_unlabeled || !self.search.applied.is_empty()) && tree.count == 0 {
                        self.fit_after_filter = true;
                    }
                    self.tree = Some(tree);
                }
                Err(error) => {
                    self.tree = None;
                    self.error = Some(error);
                }
            }
        }
    }

    fn set_order(&mut self, order: Vec<String>, cx: &mut Context<Self>) {
        if !self.search.applied.is_empty() && self.search.matches.is_none() {
            self.order = order;
            self.collapsed.clear();
            self.pan = MapPan::default();
            cx.notify();
            return;
        }
        if let Some(snapshot) = &self.snapshot {
            match snapshot.project_tree(&order, self.hide_unlabeled, self.search.matches.as_ref()) {
                Ok(tree) => {
                    self.drag_epoch = self.drag_epoch.wrapping_add(1);
                    self.order = order;
                    self.tree = Some(tree);
                    self.collapsed.clear();
                    self.pan = MapPan::default();
                    self.error = None;
                }
                Err(error) => self.error = Some(error),
            }
        }
        cx.notify();
    }

    fn submit(&mut self, change: Change, cx: &mut Context<Self>) {
        if self.command.pending() || self.closing {
            return;
        }
        if let Some(snapshot) = &self.snapshot {
            match snapshot
                .validate(snapshot.revision, &change)
                .and_then(|_| self.controller.apply(snapshot.revision, change.clone()))
            {
                Ok(()) => {
                    self.command = MapCommand::Edit(change);
                    self.error = None;
                }
                Err(error) => self.error = Some(error),
            }
        }
        cx.notify();
    }

    fn project_title(&self) -> String {
        self.project_state
            .as_ref()
            .and_then(|v| {
                v["state"]["projectRoot"].as_str().map(|s| {
                    std::path::Path::new(s)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                })
            })
            .unwrap_or_else(|| self.t("Sports meeting", "运动会").into())
    }
    fn order_preset(&self, reverse: bool) -> (String, Vec<String>) {
        let mut dimensions: Vec<_> = self
            .snapshot
            .as_ref()
            .map(|s| s.dimensions.iter().take(2).collect())
            .unwrap_or_default();
        if let Some(snapshot) = &self.snapshot {
            let day = snapshot
                .dimensions
                .iter()
                .find(|d| d.name.eq_ignore_ascii_case("Day") || d.name == "日期");
            let sport = snapshot
                .dimensions
                .iter()
                .find(|d| d.name.eq_ignore_ascii_case("Sport") || d.name == "运动");
            if let (Some(day), Some(sport)) = (day, sport) {
                dimensions = vec![day, sport];
            }
        }
        if reverse {
            dimensions.reverse();
        }
        (
            dimensions
                .iter()
                .map(|d| d.name.clone())
                .collect::<Vec<_>>()
                .join(" → "),
            dimensions.iter().map(|d| d.id.clone()).collect(),
        )
    }

    fn header(&self, cx: &Context<Self>) -> impl IntoElement {
        let stats = self
            .snapshot
            .as_ref()
            .map(|s| {
                let dimensions =
                    format!("{} {}", s.dimensions.len(), self.t("dimensions", "个维度"));
                let count = if self.hide_unlabeled || !self.search.applied.is_empty() {
                    self.tree.as_ref().map(|tree| tree.count)
                } else {
                    Some(s.videos.len())
                };
                match count {
                    Some(count) => format!("{count} {} · {dimensions}", self.t("videos", "个视频")),
                    None => dimensions,
                }
            })
            .unwrap_or_else(|| self.t("Opening graph…", "正在打开图数据库…").into());
        div()
            .v_flex()
            .flex_none()
            .px_5()
            .py_3()
            .gap_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .justify_between()
                    .child(
                        div()
                            .h_flex()
                            .flex_wrap()
                            .gap_3()
                            .child(
                                div()
                                    .text_xl()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.t("Video Map", "视频地图")),
                            )
                            .child(
                                div()
                                    .rounded_md()
                                    .px_2()
                                    .py_1()
                                    .bg(cx.theme().accent)
                                    .text_xs()
                                    .child(if self.controller.is_project() {
                                        self.t("PROJECT", "当前项目")
                                    } else {
                                        self.t("TEMPORARY DEMO", "临时演示")
                                    }),
                            ),
                    )
                    .when(!self.controller.is_project(), |header| {
                        header.child(
                            Button::new("map-language")
                                .label(if self.english { "中文" } else { "English" })
                                .small()
                                .ghost()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.set_language(!this.english, window, cx);
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .gap_3()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.project_title()),
                    )
                    .child(div().text_color(cx.theme().muted_foreground).child(stats))
                    .child(div().flex_1())
                    .child(self.preset(
                        "by-day",
                        self.order_preset(false).0,
                        self.order_preset(false).1,
                        cx,
                    ))
                    .child(self.preset(
                        "by-sport",
                        self.order_preset(true).0,
                        self.order_preset(true).1,
                        cx,
                    ))
                    .child(self.preset(
                        "all-videos",
                        self.t("Ungroup videos", "取消视频分组"),
                        vec![],
                        cx,
                    )),
            )
    }

    fn preset(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        order: Vec<String>,
        cx: &Context<Self>,
    ) -> Button {
        Button::new(id)
            .label(label)
            .small()
            .choice(self.order == order)
            .disabled(self.snapshot.is_none())
            .on_click(cx.listener(move |this, _, _, cx| this.set_order(order.clone(), cx)))
    }

    fn sidebar(&self, compact: bool, cx: &Context<Self>) -> AnyElement {
        let mut grouping = div().v_flex().gap_2();
        if let Some(snapshot) = &self.snapshot {
            for (index, id) in self.order.iter().enumerate() {
                let name = snapshot
                    .dimension(id)
                    .map(|d| d.name.clone())
                    .unwrap_or_default();
                grouping = grouping.child(
                    div()
                        .h_flex()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(format!("{}. {name}", index + 1)),
                        )
                        .child(
                            Button::new(("up", index))
                                .accessibility_label(format!(
                                    "{}: {name}",
                                    self.t("Move grouping earlier", "提前分组")
                                ))
                                .label("↑")
                                .small()
                                .ghost()
                                .disabled(index == 0)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let mut order = this.order.clone();
                                    if index > 0 {
                                        order.swap(index, index - 1);
                                    }
                                    this.set_order(order, cx);
                                })),
                        )
                        .child(
                            Button::new(("remove", index))
                                .accessibility_label(format!(
                                    "{}: {name}",
                                    self.t("Remove grouping", "移除分组")
                                ))
                                .label("×")
                                .small()
                                .ghost()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let mut order = this.order.clone();
                                    order.remove(index);
                                    this.set_order(order, cx);
                                })),
                        ),
                );
            }
        }
        let mut dimensions = div().v_flex().gap_2();
        if let Some(snapshot) = &self.snapshot {
            for (index, dimension) in snapshot.dimensions.iter().enumerate() {
                let edit_id = dimension.id.clone();
                let group_id = dimension.id.clone();
                dimensions = dimensions.child(
                    div()
                        .h_flex()
                        .gap_1()
                        .child(
                            Button::new(("dimension", index))
                                .label(dimension.name.clone())
                                .small()
                                .choice(self.editing_dimension == dimension.id)
                                .flex_1()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.editing_dimension = edit_id.clone();
                                    this.value_input
                                        .update(cx, |input, cx| input.set_value("", window, cx));
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new(("group", index))
                                .accessibility_label(format!(
                                    "{}: {}",
                                    self.t("Add grouping", "添加分组"),
                                    dimension.name
                                ))
                                .label("+")
                                .small()
                                .ghost()
                                .disabled(self.order.contains(&dimension.id))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let mut order = this.order.clone();
                                    order.push(group_id.clone());
                                    this.set_order(order, cx);
                                })),
                        ),
                );
            }
        }
        let mut content = div()
            .v_flex()
            .gap_3()
            .child(self.caption(self.t("GROUPING ORDER", "分组顺序"), cx))
            .child(grouping)
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.t(
                        "Reorder or remove levels. Use any of your dimensions.",
                        "调整或移除层级，可使用任意已有维度。",
                    )),
            )
            .child(div().h(px(1.)).bg(cx.theme().border))
            .child(self.caption(self.t("YOUR DIMENSIONS", "自定义维度"), cx))
            .child(dimensions)
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.t(
                        "Select to edit values; + adds a grouping level.",
                        "选择维度以编辑值；+ 添加分组层级。",
                    )),
            )
            .child(
                Input::new(&self.dimension_input)
                    .aria_label(self.t("Dimension name", "维度名称"))
                    .small()
                    .disabled(self.command.pending()),
            )
            .child(
                Button::new("add-dimension")
                    .label(self.t("Add dimension", "添加维度"))
                    .small()
                    .disabled(self.command.pending())
                    .on_click(cx.listener(|this, _, _, cx| {
                        let name = this.dimension_input.read(cx).value().to_string();
                        this.submit(Change::AddDimension { name }, cx);
                    })),
            );
        if let Some(dimension) = self
            .snapshot
            .as_ref()
            .and_then(|s| s.dimension(&self.editing_dimension))
        {
            content = content
                .child(div().h(px(1.)).bg(cx.theme().border))
                .child(self.caption(
                    format!("{} · {}", dimension.name, self.t("VALUES", "值")),
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .children(dimension.values.iter().map(|value| {
                            div()
                                .rounded_md()
                                .bg(cx.theme().accent)
                                .px_2()
                                .py_1()
                                .text_xs()
                                .child(value.label.clone())
                        })),
                )
                .child(
                    Input::new(&self.value_input)
                        .aria_label(self.t("Label name", "标签名称"))
                        .small()
                        .disabled(self.command.pending()),
                )
                .child(
                    Button::new("add-value")
                        .label(self.t("Add value", "添加值"))
                        .small()
                        .disabled(self.command.pending())
                        .on_click(cx.listener(|this, _, _, cx| {
                            let label = this.value_input.read(cx).value().to_string();
                            this.submit(
                                Change::AddValue {
                                    dimension: this.editing_dimension.clone(),
                                    label,
                                },
                                cx,
                            );
                        })),
                );
        }
        div()
            .id("map-sidebar")
            .w(rems(230. / 16.))
            .when(compact, |view| view.w_full())
            .flex_none()
            .p_4()
            .border_r_1()
            .border_color(cx.theme().border)
            .overflow_y_scroll()
            .child(content)
            .into_any_element()
    }

    fn caption(&self, text: impl Into<SharedString>, cx: &App) -> Div {
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground)
            .child(text.into())
    }

    fn drop_on_branch(
        &mut self,
        drag: &DraggedVideo,
        branch: &[(String, Option<u64>)],
        cx: &mut Context<Self>,
    ) {
        if self.command.pending() || self.closing || drag.epoch != self.drag_epoch {
            return;
        }
        match self
            .controller
            .reclassify(drag.source.clone(), branch.to_vec())
        {
            Ok(()) => self.command = MapCommand::Pending,
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }

    fn drop_target(
        &self,
        element: Stateful<Div>,
        branch: Vec<(String, Option<u64>)>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        element
            .drag_over::<DraggedVideo>(|style, _, _, cx| {
                style
                    .border_2()
                    .border_color(cx.theme().primary)
                    .bg(cx.theme().accent)
            })
            .on_drop(cx.listener(move |this, drag: &DraggedVideo, _, cx| {
                this.drop_on_branch(drag, &branch, cx)
            }))
    }

    fn inspector(&self, compact: bool, cx: &Context<Self>) -> AnyElement {
        let mut content = div()
            .v_flex()
            .gap_4()
            .child(self.caption(self.t("SELECTED VIDEO", "已选视频"), cx));
        if let Some(snapshot) = &self.snapshot
            && let Some(video) = snapshot.videos.iter().find(|v| v.id == self.selected)
        {
            content = content
                    .child(div().v_flex().gap_2().p_3().rounded_lg().bg(cx.theme().accent)
                        .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(video.title.clone()))
                        .child(div().text_xs().child(format!("{} · {}", video.file_name, super::panels::timecode(video.duration_seconds as f64))))
                        .child(div().text_xs().text_color(cx.theme().muted_foreground).child(if self.controller.is_project() { self.t("Switch to Preview to play this video", "切换到预览页面播放此视频") } else { self.t("Synthetic metadata · no playback", "模拟元数据 · 无视频播放") })))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child(if self.controller.is_project() { self.t("Choose a label in each dimension, or leave it unassigned. Changes are saved to this project.", "每个维度可选择一个标签，也可留空。更改保存在当前项目中。") } else { self.t("Click values to assign or remove them. Every dimension is optional; multiple values are allowed.", "点击值以添加或移除。所有维度均为可选，支持多个值。") }));
            for (dimension_index, dimension) in snapshot.dimensions.iter().enumerate() {
                let mut values = div().flex().min_w_0().flex_wrap().gap_1();
                for (value_index, value) in dimension.values.iter().enumerate() {
                    let assigned = video
                        .assignments
                        .get(&dimension.id)
                        .is_some_and(|values| values.contains(&value.id));
                    let change = Change::Assign {
                        video: video.id.clone(),
                        dimension: dimension.id.clone(),
                        value: value.id.clone(),
                        assigned: !assigned,
                    };
                    let button = Button::new(SharedString::from(format!(
                        "assign-{dimension_index}-{value_index}"
                    )))
                    .label(value.label.clone())
                    .tooltip(value.label.clone())
                    .min_w_0()
                    .max_w(relative(1.))
                    .small()
                    .choice(assigned)
                    .disabled(self.command.pending())
                    .on_click(cx.listener(move |this, _, _, cx| this.submit(change.clone(), cx)));
                    let target = div()
                        .id(SharedString::from(format!(
                            "label-drop-{dimension_index}-{value_index}"
                        )))
                        .min_w_0()
                        .max_w(relative(1.))
                        .child(button);
                    values = values.child(
                        if self.controller.is_project()
                            && let Ok(id) = value.id.parse::<u64>()
                        {
                            self.drop_target(target, vec![(dimension.id.clone(), Some(id))], cx)
                        } else {
                            target
                        },
                    );
                }
                if self.controller.is_project() {
                    let assigned = video
                        .assignments
                        .get(&dimension.id)
                        .and_then(|ids| ids.last());
                    let clear = assigned.map(|value| Change::Assign {
                        video: video.id.clone(),
                        dimension: dimension.id.clone(),
                        value: value.clone(),
                        assigned: false,
                    });
                    let button = Button::new(("clear-map-label", dimension_index))
                        .accessibility_label(format!(
                            "{} · {}",
                            self.t("Clear dimension", "清除该维度"),
                            dimension.name
                        ))
                        .label(self.t("Clear dimension", "清除该维度"))
                        .small()
                        .disabled(clear.is_none() || self.command.pending())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(change) = &clear {
                                this.submit(change.clone(), cx);
                            }
                        }));
                    let target = div().id(("clear-map-drop", dimension_index)).child(button);
                    values = values.child(self.drop_target(
                        target,
                        vec![(dimension.id.clone(), None)],
                        cx,
                    ));
                }
                if dimension.values.is_empty() {
                    values = values.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(self.t("Add values in the left panel.", "在左侧面板添加值。")),
                    );
                }
                content = content.child(
                    div()
                        .id(("map-inspector-dimension", dimension_index))
                        .role(Role::Group)
                        .aria_label(dimension.name.clone())
                        .v_flex()
                        .gap_2()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(dimension.name.clone()),
                        )
                        .child(values),
                );
            }
        }
        div()
            .id("map-inspector")
            .w(rems(280. / 16.))
            .when(compact, |view| view.w_full())
            .flex_none()
            .p_4()
            .border_l_1()
            .border_color(cx.theme().border)
            .overflow_y_scroll()
            .child(content)
            .into_any_element()
    }

    fn reveal_node(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(tree) = &self.tree else {
            return;
        };
        let (nodes, _, _) = layout(tree, &self.collapsed);
        let Some(node) = nodes.iter().find(|node| node.node.key == key) else {
            return;
        };
        self.zoom = self.zoom.max(0.9);
        let zoom = self.zoom * self.ui_scale;
        let margin = 12. * self.ui_scale;
        let x = node.x * zoom;
        let y = node.y * zoom;
        let visible_width = (self.map_size.width.as_f32() - 2. * margin).max(CARD_WIDTH * zoom);
        let visible_height =
            (self.map_size.height.as_f32() - self.controls_height.as_f32() - 4. * margin)
                .max(CARD_HEIGHT * zoom);
        self.pan.offset.x = px(self
            .pan
            .offset
            .x
            .as_f32()
            .clamp(margin - x, margin + visible_width - x - CARD_WIDTH * zoom));
        self.pan.offset.y = px(self
            .pan
            .offset
            .y
            .as_f32()
            .clamp(margin - y, margin + visible_height - y - CARD_HEIGHT * zoom));
        self.pan.finish();
        cx.notify();
    }

    fn pan_by(&mut self, x: f32, y: f32) {
        self.pan.finish();
        self.pan.offset += point(px(x), px(y));
    }

    fn map(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(tree) = &self.tree else {
            return div()
                .flex_1()
                .h_flex()
                .justify_center()
                .child(self.t("Preparing video map…", "正在准备视频地图…"))
                .into_any_element();
        };
        if tree.count == 0 {
            self.node_focus.clear();
            let empty = if !self.search.applied.is_empty()
                && self.snapshot.as_ref().is_some_and(|s| !s.videos.is_empty())
            {
                self.t(
                    "No videos match the current map filters",
                    "没有视频符合当前地图筛选条件",
                )
            } else if self.hide_unlabeled
                && self.snapshot.as_ref().is_some_and(|s| !s.videos.is_empty())
            {
                self.t("No labeled videos to show", "没有可显示的已标记视频")
            } else {
                self.t("No videos to show", "没有可显示的视频")
            };
            return div()
                .id("map-filter-empty")
                .role(Role::Status)
                .aria_label(empty)
                .aria_live(accesskit::Live::Polite)
                .flex_1()
                .h_flex()
                .items_center()
                .justify_center()
                .child(empty)
                .into_any_element();
        }
        let (nodes, width, height) = layout(tree, &self.collapsed);
        if self.fit_after_filter && self.map_size.width > px(0.) && self.map_size.height > px(0.) {
            self.fit_after_filter = false;
            self.fit_layout(width, height);
        }
        self.node_focus
            .retain(|key, _| nodes.iter().any(|node| node.node.key == *key));
        for node in &nodes {
            if !self.node_focus.contains_key(&node.node.key) {
                let key = node.node.key.clone();
                let handle = cx.focus_handle().tab_stop(true);
                let subscription = cx.on_focus(&handle, window, move |this, window, cx| {
                    if window.last_input_was_keyboard() {
                        this.reveal_node(&key, cx);
                    }
                });
                self.node_focus
                    .insert(node.node.key.clone(), (handle, subscription));
            }
        }
        let zoom = self.zoom * self.ui_scale;
        let line_color = ui_color("graphic", cx);
        let lines: Vec<_> = nodes
            .iter()
            .filter_map(|node| {
                node.parent.map(|parent| {
                    (
                        nodes[parent].x + CARD_WIDTH,
                        nodes[parent].y + CARD_HEIGHT / 2.,
                        node.x,
                        node.y + CARD_HEIGHT / 2.,
                    )
                })
            })
            .collect();
        let mut map = div()
            .absolute()
            .left(self.pan.offset.x)
            .top(self.pan.offset.y)
            .flex_none()
            .w(px(width * zoom))
            .h(px(height * zoom))
            .child(
                canvas(
                    move |_, _, _| (),
                    move |bounds, _, window, _| {
                        for (x1, y1, x2, y2) in &lines {
                            let p = |x, y| bounds.origin + point(px(x * zoom), px(y * zoom));
                            let mid = (x1 + x2) / 2.;
                            let mut path = PathBuilder::stroke(px(1.5));
                            path.move_to(p(*x1, *y1));
                            path.cubic_bezier_to(p(*x2, *y2), p(mid, *y1), p(mid, *y2));
                            if let Ok(path) = path.build() {
                                window.paint_path(path, line_color);
                            }
                        }
                    },
                )
                .absolute()
                .size_full(),
            );
        for placed in &nodes {
            let (title, subtitle, selected) = match &placed.node.kind {
                NodeKind::Root => (
                    self.project_title(),
                    format!(
                        "{} {}",
                        placed.node.count,
                        self.t("unique videos", "个独立视频")
                    ),
                    false,
                ),
                NodeKind::Group { dimension, value } => {
                    let d = self
                        .snapshot
                        .as_ref()
                        .and_then(|snapshot| snapshot.dimension(dimension));
                    let label = value
                        .as_ref()
                        .and_then(|id| d?.values.iter().find(|v| &v.id == id))
                        .map(|v| v.label.clone());
                    (
                        label.unwrap_or_else(|| self.t("Unassigned", "未分配").into()),
                        format!(
                            "{} · {} {}",
                            d.map_or(dimension.as_str(), |d| d.name.as_str()),
                            placed.node.count,
                            self.t("videos", "个视频")
                        ),
                        false,
                    )
                }
                NodeKind::Video(id) => {
                    let video = self
                        .snapshot
                        .as_ref()
                        .and_then(|s| s.videos.iter().find(|v| v.id == *id));
                    (
                        video.map(|v| v.title.clone()).unwrap_or_default(),
                        video
                            .map(|v| format!("▶  {} · {:02}s", v.file_name, v.duration_seconds))
                            .unwrap_or_default(),
                        id == &self.selected,
                    )
                }
            };
            let leaf = matches!(placed.node.kind, NodeKind::Video(_));
            let key = placed.node.key.clone();
            let kind = placed.node.kind.clone();
            let marker = if selected {
                "✓ "
            } else if leaf {
                ""
            } else if self.collapsed.contains(&key) {
                "+ "
            } else {
                "− "
            };
            let mut card = div()
                .id(SharedString::from(key.clone()))
                .role(Role::Button)
                .aria_label(format!("{title}, {subtitle}"))
                .when(!leaf, |node| {
                    node.aria_expanded(!self.collapsed.contains(&key))
                })
                .track_focus(&self.node_focus[&key].0)
                .when(leaf, |node| {
                    node.aria_toggled(if selected {
                        accesskit::Toggled::True
                    } else {
                        accesskit::Toggled::False
                    })
                })
                .absolute()
                .left(px(placed.x * zoom))
                .top(px(placed.y * zoom))
                .w(px(CARD_WIDTH * zoom))
                .h(px(CARD_HEIGHT * zoom))
                .px(px(10. * zoom))
                .v_flex()
                .justify_center()
                .gap(px(3. * zoom))
                .rounded_md()
                .border_1()
                .border_color(if selected {
                    cx.theme().primary
                } else {
                    ui_color("border-strong", cx)
                })
                .when(selected, |node| node.border_2())
                .focus_visible(|style| style.border_2().border_color(cx.theme().ring))
                .bg(if selected {
                    cx.theme().accent
                } else if leaf {
                    cx.theme().background
                } else {
                    cx.theme().secondary
                })
                .cursor(if self.pan.dragging() {
                    CursorStyle::ClosedHand
                } else if leaf && self.command.pending() {
                    CursorStyle::Arrow
                } else {
                    CursorStyle::PointingHand
                })
                .when(!selected, |node| {
                    node.hover(|style| style.bg(cx.theme().secondary_hover))
                })
                .child(
                    div()
                        .truncate()
                        .text_size(px(12. * zoom))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("{marker}{title}")),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(10. * zoom))
                        .text_color(cx.theme().muted_foreground)
                        .child(subtitle),
                )
                .on_click(cx.listener(move |this, event, _, cx| {
                    if !matches!(event, ClickEvent::Mouse(_)) || !this.pan.suppress_click {
                        this.activate_node(&kind, &key, cx);
                    }
                }));
            if self.controller.is_project()
                && !self.command.pending()
                && let Some(context) = &self.project_state
            {
                match &placed.node.kind {
                    NodeKind::Video(id) => {
                        let source = MapDragSource {
                            video: id.clone(),
                            generation: context["state"]["projectGeneration"].as_u64().unwrap_or(0),
                            revision: context["state"]["mapRevision"]
                                .as_str()
                                .unwrap_or_default()
                                .into(),
                        };
                        let view = cx.weak_entity();
                        card = card
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.pan.suppress_click = false;
                                    cx.stop_propagation();
                                }),
                            )
                            .on_drag(
                                DraggedVideo {
                                    source,
                                    epoch: self.drag_epoch,
                                    title,
                                },
                                move |drag, _, _, cx| {
                                    let _ = view.update(cx, |this, _| this.dragging_video = true);
                                    cx.new(|_| drag.clone())
                                },
                            );
                    }
                    NodeKind::Group { .. } => {
                        if let Some(branch) = project_drop_branch(placed, &nodes) {
                            card = self.drop_target(card, branch, cx);
                        }
                    }
                    NodeKind::Root => {}
                }
            }
            map = map.child(card);
        }
        let entity = cx.entity().clone();
        let on_move = cx.listener(|this, event: &MouseMoveEvent, _, cx| {
            let changed = if event.dragging() {
                this.pan.move_to(event.position)
            } else {
                this.pan.finish()
            };
            if changed {
                cx.notify();
            }
        });
        let on_up = cx.listener(|this, event: &MouseUpEvent, _, cx| {
            if event.button == MouseButton::Left {
                this.dragging_video = false;
                if this.pan.finish() {
                    cx.notify();
                }
            }
        });
        div()
            .id("video-map-canvas")
            .role(Role::Group)
            .aria_label(self.t(
                "Video Map. Arrow keys pan the view.",
                "视频地图。使用方向键移动视图。",
            ))
            .focusable()
            .tab_stop(true)
            .focus_visible(|style| style.border_2().border_color(cx.theme().ring))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let m = event.keystroke.modifiers;
                if m.control || m.platform || m.alt {
                    return;
                }
                let step = if m.shift { 160. } else { 60. };
                let (x, y) = match event.keystroke.key.as_str() {
                    "left" => (step, 0.),
                    "right" => (-step, 0.),
                    "up" => (0., step),
                    "down" => (0., -step),
                    _ => return,
                };
                this.pan_by(x, y);
                window.prevent_default();
                cx.stop_propagation();
                cx.notify();
            }))
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .cursor(if self.pan.dragging() {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, _| {
                    this.pan.begin(event.position);
                }),
            )
            .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                // Stacked layouts need ordinary wheel scrolling to reach the inspector.
                if window.viewport_size().width.as_f32() < 1100. * this.ui_scale
                    && !event.modifiers.shift
                {
                    return;
                }
                if this.pan.drag.is_none() {
                    let mut delta = event.delta.pixel_delta(window.line_height());
                    if event.modifiers.shift && delta.x == px(0.) {
                        delta = point(delta.y, px(0.));
                    }
                    this.pan.offset += delta;
                    cx.notify();
                }
                cx.stop_propagation();
            }))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        entity.update(cx, |this, _| {
                            this.map_size = bounds.size;
                            if this.fit_after_filter
                                && bounds.size.width > px(0.)
                                && bounds.size.height > px(0.)
                            {
                                let entity = entity.clone();
                                window.on_next_frame(move |_, cx| {
                                    entity.update(cx, |_, cx| cx.notify())
                                });
                            }
                        })
                    },
                    move |_, _, window, _| {
                        // Window listeners retain a gesture beyond the canvas bounds,
                        // including when the entire graph has been dragged offscreen.
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                            if phase.capture() {
                                on_move(event, window, cx);
                            }
                        });
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                            if phase.capture() {
                                on_up(event, window, cx);
                            }
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(map)
            .child(self.camera_controls(cx))
            .into_any_element()
    }

    fn activate_node(&mut self, kind: &NodeKind, key: &str, cx: &mut Context<Self>) {
        match kind {
            NodeKind::Video(id) => {
                if self.command.pending() || self.closing {
                    return;
                }
                match self
                    .controller
                    .select(self.snapshot.as_ref().map_or(0, |s| s.revision), id.clone())
                {
                    Err(error) => self.error = Some(error),
                    Ok(()) if self.controller.is_project() => {
                        self.command = MapCommand::Pending;
                    }
                    Ok(()) => self.selected = id.clone(),
                }
            }
            _ => {
                if !self.collapsed.remove(key) {
                    self.collapsed.insert(key.into());
                }
            }
        }
        cx.notify();
    }

    fn zoom_by(&mut self, factor: f32) {
        let next = (self.zoom * factor).clamp(0.001, 1.5);
        let center = point(self.map_size.width / 2., self.map_size.height / 2.);
        self.pan.offset = center - (center - self.pan.offset) * (next / self.zoom);
        self.pan.finish();
        self.zoom = next;
    }

    fn fit_view(&mut self) {
        if let Some(tree) = &self.tree {
            let (_, width, height) = layout(tree, &self.collapsed);
            self.fit_layout(width, height);
        }
    }

    fn fit_layout(&mut self, width: f32, height: f32) {
        let available_width = f32::from(self.map_size.width);
        // Leave space beneath the graph for the floating controls.
        let available_height =
            (f32::from(self.map_size.height) - self.controls_height.as_f32() - 32. * self.ui_scale)
                .max(1.);
        self.zoom = ((available_width - 32.).max(1.) / width)
            .min((available_height - 32.).max(1.) / height)
            / self.ui_scale;
        self.zoom = self.zoom.min(1.5);
        self.pan = MapPan {
            offset: point(
                px((available_width - width * self.zoom * self.ui_scale) / 2.),
                px((available_height - height * self.zoom * self.ui_scale) / 2.),
            ),
            ..Default::default()
        };
    }

    fn camera_controls(&self, cx: &Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        div()
            .id("video-map-controls")
            .absolute()
            .right(rems(1.))
            .max_w(relative(0.95))
            .flex_wrap()
            .bottom(rems(1.))
            .h_flex()
            .gap_1()
            .p_2()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .shadow_md()
            .cursor_default()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .children(
                [
                    ("pan-left", "←", self.t("Pan left", "向左平移"), 60., 0.),
                    ("pan-up", "↑", self.t("Pan up", "向上平移"), 0., 60.),
                    ("pan-down", "↓", self.t("Pan down", "向下平移"), 0., -60.),
                    ("pan-right", "→", self.t("Pan right", "向右平移"), -60., 0.),
                ]
                .into_iter()
                .map(|(id, label, name, x, y)| {
                    Button::new(id)
                        .label(label)
                        .accessibility_label(name)
                        .tooltip(name)
                        .small()
                        .ghost()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pan_by(x, y);
                            cx.notify();
                        }))
                }),
            )
            .child(
                Button::new("zoom-out")
                    .accessibility_label(self.t("Zoom out", "缩小"))
                    .label("−")
                    .tooltip(self.t("Zoom out", "缩小"))
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.zoom_by(1. / 1.2);
                        cx.notify();
                    })),
            )
            .child(div().min_w(rems(40. / 16.)).text_center().text_xs().child(
                if self.zoom < 0.01 {
                    format!("{:.1}%", self.zoom * 100.)
                } else {
                    format!("{:.0}%", self.zoom * 100.)
                },
            ))
            .child(
                Button::new("zoom-in")
                    .accessibility_label(self.t("Zoom in", "放大"))
                    .label("+")
                    .tooltip(self.t("Zoom in", "放大"))
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.zoom_by(1.2);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("map-fit")
                    .label(self.t("Fit", "适应"))
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.fit_view();
                        cx.notify();
                    })),
            )
            .child(
                Button::new("map-reset")
                    .label(self.t("Reset view", "重置视图"))
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.zoom = DEFAULT_ZOOM;
                        this.pan = MapPan::default();
                        this.collapsed.clear();
                        cx.notify();
                    })),
            )
            .child(
                canvas(
                    move |bounds, _, cx| {
                        entity.update(cx, |this, _| this.controls_height = bounds.size.height);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
    }

    fn toolbar(&self, cx: &Context<Self>) -> impl IntoElement {
        let breadcrumb = self
            .snapshot
            .as_ref()
            .map(|s| {
                self.order
                    .iter()
                    .filter_map(|id| s.dimension(id).map(|d| d.name.as_str()))
                    .collect::<Vec<_>>()
                    .join(" → ")
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.t("Ungrouped", "未分组").into());
        div()
            .h_flex()
            .flex_none()
            .min_h(rems(44. / 16.))
            .px_3()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(breadcrumb),
            )
            .when(self.controller.is_project(), |toolbar| {
                toolbar.child(
                    Button::new("hide-unlabeled")
                        .small()
                        .choice(self.hide_unlabeled)
                        .label(self.t("Hide unlabeled videos", "隐藏未标记视频"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.cancel_gesture(window, cx);
                            this.hide_unlabeled = !this.hide_unlabeled;
                            this.error = None;
                            this.rebuild();
                            // An empty projection has no canvas. Keep this fit pending
                            // until the first labeled clip can be laid out.
                            this.fit_after_filter = true;
                            cx.notify();
                        })),
                )
            })
            .child(
                Button::new("map-expand")
                    .label(self.t("Expand all", "展开全部"))
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.collapsed.clear();
                        cx.notify();
                    })),
            )
    }
}

impl Render for VideoMapView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = window.rem_size().as_f32() / 16.;
        if self.ui_scale != scale {
            self.pan.finish();
            self.pan.offset *= scale / self.ui_scale;
            self.ui_scale = scale;
        }
        let compact =
            window.viewport_size().width.as_f32() < 1100. * window.rem_size().as_f32() / 16.;
        let map = self.map(window, cx);
        let page = div()
            .id("video-map-page")
            .v_flex()
            .size_full()
            .overflow_hidden()
            .when(compact, |view| view.overflow_y_scroll())
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .text_size(rems(13. / 16.))
            .child(self.header(cx))
            .when_some(self.error.clone(), |view, error| {
                view.child(
                    div()
                        .flex_none()
                        .px_4()
                        .py_2()
                        .bg(cx.theme().accent)
                        .child(error),
                )
            })
            .child(
                div()
                    .h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .when(compact, |row| row.flex_col().flex_none().min_h_0())
                    .child(self.sidebar(compact, cx))
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .when(compact, |view| {
                                view.h(px((window.viewport_size().height.as_f32() - 120. * scale)
                                    .max(280. * scale)))
                                    .flex_none()
                                    .w_full()
                            })
                            .child(self.toolbar(cx))
                            .when(self.controller.is_project(), |view| view.child(self.search_bar(cx)))
                            .child(map),
                    )
                    .child(self.inspector(compact, cx)),
            )
            .child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .flex_none()
                    .min_h(rems(34. / 16.))
                    .px_4()
                    .gap_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(if self.closing {
                        self.t("Closing Video Map…", "正在关闭视频地图…")
                    } else if self.command.pending() {
                        self.t("Saving graph…", "正在保存图数据…")
                    } else if self.controller.is_project() {
                        self.t("Saved to project", "已保存到项目")
                    } else {
                        self.t(
                            "Temporary session · discarded when this window closes",
                            "临时会话 · 关闭此窗口后丢弃",
                        )
                    })
                    .child(div().flex_1())
                    .child(if self.controller.is_project() {
                        self.t("Drag a video to a branch or inspector label to classify it. Drag the background to pan.", "将视频拖到分支或右侧标签进行分类，拖动背景可平移地图。")
                    } else { self.t(
                        "Pan: arrows, buttons or drag · collapse: click",
                        "方向键、按钮或拖动以移动 · 点击分支以折叠",
                    )}),
            );
        div()
            .relative()
            .size_full()
            .child(page)
            .children(self.search_popup(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{MapCommand, MapPan, layout};
    use folder::video_map::Change;
    use gpui::{point, px};
    use std::collections::HashSet;

    #[test]
    fn map_refreshes_do_not_acknowledge_pending_edits_or_selections() {
        let mut command = MapCommand::Loading;
        assert!(command.accept(None).unwrap().is_none());
        assert!(!command.pending());
        command = MapCommand::Edit(Change::AddDimension {
            name: "Draft".into(),
        });
        assert!(command.accept(None).unwrap().is_none());
        assert!(command.pending());
        assert!(matches!(command, MapCommand::Edit(_)));
        assert_eq!(
            command
                .accept(Some(Err("Rules changed".into())))
                .unwrap_err(),
            "Rules changed"
        );
        assert!(!command.pending());
        // A failed save never returns a draft for the view to clear. Only a
        // later successful retry can clear it; idle snapshots cannot do so.
        assert!(command.accept(None).unwrap().is_none());
        command = MapCommand::Edit(Change::AddDimension {
            name: "Draft".into(),
        });
        assert!(
            matches!(command.accept(Some(Ok(()))).unwrap(), Some(Change::AddDimension { name }) if name == "Draft")
        );
        command = MapCommand::Pending;
        assert!(command.pending());
        assert!(command.accept(None).unwrap().is_none());
        assert!(command.pending());
        assert!(command.accept(Some(Ok(()))).unwrap().is_none());
        assert!(!command.pending());
    }

    #[test]
    fn map_pan_moves_freely_and_does_not_turn_drags_into_node_clicks() {
        let mut pan = MapPan::default();
        pan.begin(point(px(50.), px(50.)));
        assert!(!pan.move_to(point(px(52.), px(51.))));
        assert!(!pan.suppress_click);
        assert_eq!(pan.offset, point(px(0.), px(0.)));
        assert!(pan.move_to(point(px(150.), px(130.))));
        assert_eq!(pan.offset, point(px(100.), px(80.)));
        assert!(pan.dragging());
        // Returning to the press position is still a drag, not a click.
        assert!(pan.move_to(point(px(50.), px(50.))));
        assert!(pan.finish());
        assert!(pan.suppress_click);
        assert!(!pan.dragging());
        assert!(!pan.move_to(point(px(500.), px(500.))));
        pan.begin(point(px(150.), px(130.)));
        assert!(!pan.suppress_click);
        assert!(pan.move_to(point(px(-50.), px(-50.))));
        assert_eq!(pan.offset, point(px(-200.), px(-180.)));
        pan.finish();
        pan.begin(point(px(10.), px(10.)));
        pan.move_to(point(px(110.), px(110.)));
        assert_eq!(pan.offset, point(px(-100.), px(-80.)));
    }

    #[test]
    fn collapsing_a_branch_preserves_its_place_and_other_video_nodes() {
        let tree = folder::video_map::sports_meeting()
            .tree(&["day".into(), "sport".into()])
            .unwrap();
        let (expanded, _, _) = layout(&tree, &HashSet::new());
        let (collapsed, _, _) = layout(&tree, &HashSet::from([tree.children[0].key.clone()]));
        assert!(collapsed.len() < expanded.len());
        assert!(collapsed.iter().any(|p| p.node.key == tree.children[0].key));
        assert!(!collapsed.iter().any(|p| {
            p.node
                .key
                .starts_with(&format!("{}/", tree.children[0].key))
        }));
        assert!(
            collapsed
                .iter()
                .all(|p| p.x.is_finite() && p.y.is_finite() && p.y >= 0.)
        );
    }
}
