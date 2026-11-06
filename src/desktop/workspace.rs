//! Native rendering of the web workspace's five panels and layout presets.
use super::*;
use gpui_component::resizable::{ResizableState, h_resizable, resizable_panel, v_resizable};

pub(super) fn apply_theme(cx: &mut App) {
    // Keep these colors aligned with desktop/renderer/styles.css.
    let theme = Theme::global_mut(cx);
    let dark = theme.mode == ThemeMode::Dark;
    let color = |light, dark_value| rgb(if dark { dark_value } else { light }).into();
    theme.font_size = px(13.);
    theme.radius = px(4.);
    theme.background = color(0xffffff, 0x151921);
    theme.foreground = color(0x202b3b, 0xe3e7ee);
    theme.border = color(0xd6dde8, 0x2d3542);
    theme.input = theme.border;
    theme.muted_foreground = color(0x52647b, 0x92a1b6);
    theme.secondary = color(0xf7f9fc, 0x171b23);
    theme.secondary_foreground = theme.foreground;
    theme.secondary_hover = color(0xedf3fb, 0x1d2633);
    theme.accent = color(0xdce9fc, 0x21334c);
    theme.accent_foreground = theme.foreground;
    theme.primary = color(0x255bb4, 0x467cca);
    theme.primary_foreground = rgb(0xffffff).into();
    theme.popover = theme.background;
    theme.popover_foreground = theme.foreground;
    theme.list = theme.background;
    theme.list_hover = theme.secondary_hover;
    theme.selection = theme.accent;
}

impl Desktop {
    pub(super) fn heading(&self, title: impl Into<SharedString>, cx: &App) -> Div {
        div()
            .h_flex()
            .flex_none()
            .h(px(36.))
            .px_3()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .font_weight(FontWeight::SEMIBOLD)
            .child(title.into())
    }
    pub(super) fn workspace(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let size = window.viewport_size();
        let height = (size.height - px(64.)).max(px(400.));
        let (rows, top, bottom) = match self.preset {
            1 => ([0.68, 0.12, 0.20], 0.68, 0.58),
            2 => ([0.40, 0.12, 0.48], 0.45, 0.70),
            _ => ([0.56, 0.16, 0.28], 0.50, 0.58),
        };
        let rows = self.row_fractions.unwrap_or(rows);
        let top = self.column_fractions[0].unwrap_or(top);
        let bottom = self.column_fractions[1].unwrap_or(bottom);
        let id =
            |name| ElementId::Name(SharedString::from(format!("{name}-{}", self.layout_epoch)));
        let mut group = v_resizable(id("rows")).on_resize(cx.listener(
            |this, state: &Entity<ResizableState>, _, cx| {
                let sizes = state.read(cx).sizes();
                if sizes.len() == 3 {
                    let total = sizes.iter().fold(px(0.), |sum, size| sum + *size);
                    if total > px(0.) {
                        this.row_fractions =
                            Some([sizes[0] / total, sizes[1] / total, sizes[2] / total]);
                    }
                }
            },
        ));
        if self.visible[0] || self.visible[1] {
            let mut pair = h_resizable(id("top")).on_resize(cx.listener(
                |this, state: &Entity<ResizableState>, _, cx| {
                    let sizes = state.read(cx).sizes();
                    if sizes.len() == 2 && sizes[0] + sizes[1] > px(0.) {
                        this.column_fractions[0] = Some(sizes[0] / (sizes[0] + sizes[1]));
                    }
                },
            ));
            if self.visible[0] {
                pair = pair.child(
                    resizable_panel()
                        .size(size.width * top)
                        .size_range(px(220.)..Pixels::MAX)
                        .child(self.preview_panel(cx)),
                );
            }
            if self.visible[1] {
                pair = pair.child(
                    resizable_panel()
                        .size(size.width * (1. - top))
                        .size_range(px(220.)..Pixels::MAX)
                        .child(self.library(cx)),
                );
            }
            group = group.child(
                resizable_panel()
                    .size(height * rows[0])
                    .size_range(px(200.)..Pixels::MAX)
                    .child(pair),
            );
        }
        if self.visible[2] {
            group = group.child(
                resizable_panel()
                    .size(height * rows[1])
                    .size_range(px(104.)..Pixels::MAX)
                    .child(self.filmstrip(cx)),
            );
        }
        if self.visible[3] || self.visible[4] {
            let mut pair = h_resizable(id("bottom")).on_resize(cx.listener(
                |this, state: &Entity<ResizableState>, _, cx| {
                    let sizes = state.read(cx).sizes();
                    if sizes.len() == 2 && sizes[0] + sizes[1] > px(0.) {
                        this.column_fractions[1] = Some(sizes[0] / (sizes[0] + sizes[1]));
                    }
                },
            ));
            if self.visible[3] {
                pair = pair.child(
                    resizable_panel()
                        .size(size.width * bottom)
                        .size_range(px(220.)..Pixels::MAX)
                        .child(self.tags(cx)),
                );
            }
            if self.visible[4] {
                pair = pair.child(
                    resizable_panel()
                        .size(size.width * (1. - bottom))
                        .size_range(px(220.)..Pixels::MAX)
                        .child(self.metadata(cx)),
                );
            }
            group = group.child(
                resizable_panel()
                    .size(height * rows[2])
                    .size_range(px(140.)..Pixels::MAX)
                    .child(pair),
            );
        }
        if !self.visible.iter().any(|visible| *visible) {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Button::new("restore-layout")
                        .label(self.t("Restore default layout", "恢复默认布局"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.visible = [true; 5];
                            this.preset = 0;
                            this.row_fractions = None;
                            this.column_fractions = [None, None];
                            this.layout_epoch += 1;
                            cx.notify();
                        })),
                )
                .into_any_element();
        }
        group.into_any_element()
    }
    pub(super) fn update_placeholders(&self, window: &mut Window, cx: &mut App) {
        for (key, label) in [
            ("search", self.t("Search media…", "搜索素材…")),
            ("time", self.t("Seconds", "秒")),
            ("date", "YYYYMMDD"),
            ("name", self.t("Tag name", "标签名称")),
            ("shortcut", self.t("e.g. A, Ctrl+1", "例如 A、Ctrl+1")),
        ] {
            self.inputs[key].update(cx, |input, cx| input.set_placeholder(label, window, cx));
        }
    }
    pub(super) fn save_date(&mut self, cx: &App) {
        let date = self.value("date", cx);
        let command = json!({"type":"manual_date","value":date});
        if let Err(error) = self.host.command(command, &self.date_context) {
            self.error = Some(error);
        } else {
            self.pending_date = Some(date);
        }
    }
    pub(super) fn reveal_selection(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        if let Some(index) = self.state()["selected"].as_u64().map(|v| v as usize)
            && let Some(position) = self.visible_indices().iter().position(|v| *v == index)
        {
            let width = self.strip_scroll.bounds().size.width.as_f32();
            let left = -self.strip_scroll.offset().x.as_f32();
            let x = position as f32 * 140.;
            let next = if x < left {
                x
            } else if x + 140. > left + width {
                (x + 140. - width).max(0.)
            } else {
                left
            };
            self.strip_scroll.set_offset(point(px(-next), px(0.)));
        }
        if let Some(path) = self.selected().map(|item| path_components(item).join("/")) {
            self.tree_collapsed
                .retain(|folder| !path.starts_with(&format!("{folder}/")));
            if let Some(index) = self.state()["selected"].as_u64().map(|v| v as usize)
                && let Some(row) = self
                    .library_rows()
                    .iter()
                    .position(|(_, i, _)| *i == Some(index))
            {
                self.library_scroll
                    .scroll_to_item(row, ScrollStrategy::Center);
            }
        }
    }
    pub(super) fn has_duplicate_rules(&self) -> bool {
        let mut keys = HashSet::new();
        self.state()["rules"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|rule| {
                !keys.insert((
                    rule["tree"].as_str().unwrap_or("").to_owned(),
                    rule["parent"].as_u64(),
                    folder::tagging::tag_name_key(rule["name"].as_str().unwrap_or("")),
                ))
            })
    }
    pub(super) fn tag_path(&self, id: u64) -> String {
        let mut parts = Vec::new();
        let mut next = Some(id);
        let rules = self.state()["rules"].as_array();
        while let Some(id) = next {
            if parts.len() > 64 {
                break;
            }
            let Some(rule) = rules.and_then(|rules| rules.iter().find(|rule| rule["id"] == id))
            else {
                break;
            };
            parts.push(rule["name"].as_str().unwrap_or("").to_owned());
            next = rule["parent"].as_u64();
        }
        parts.reverse();
        parts.join(" / ")
    }
}

pub(super) fn path_components(item: &Value) -> Vec<&str> {
    item["pathComponents"]
        .as_array()
        .map(|parts| parts.iter().filter_map(Value::as_str).collect())
        .unwrap_or_else(|| item["path"].as_str().unwrap_or("").split('/').collect())
}
