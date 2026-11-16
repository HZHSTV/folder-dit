//! Native rendering of the web workspace's five panels and layout presets.
use super::*;
use gpui_component::resizable::{ResizableState, h_resizable, resizable_panel, v_resizable};

fn visible_fractions<const N: usize>(fractions: [f32; N], visible: [bool; N]) -> [f32; N] {
    let total: f32 = fractions
        .iter()
        .zip(visible)
        .filter_map(|(f, shown)| shown.then_some(f))
        .sum();
    std::array::from_fn(|i| {
        if visible[i] && total > 0. {
            fractions[i] / total
        } else {
            0.
        }
    })
}

fn resized_rows(mut fractions: [f32; 3], visible: [bool; 3], sizes: &[f32]) -> Option<[f32; 3]> {
    if sizes.len() != visible.iter().filter(|shown| **shown).count()
        || sizes.iter().any(|size| !size.is_finite() || *size <= 0.)
    {
        return None;
    }
    let total: f32 = sizes.iter().sum();
    if total <= 0. {
        return None;
    }
    // Preserve hidden rows' shares, and redistribute only the visible share.
    let share: f32 = fractions
        .iter()
        .zip(visible)
        .filter_map(|(f, shown)| shown.then_some(f))
        .sum();
    let mut sizes = sizes.iter();
    for (fraction, shown) in fractions.iter_mut().zip(visible) {
        if shown {
            *fraction = sizes.next()? / total * share;
        }
    }
    Some(fractions)
}

pub(super) fn apply_theme(cx: &mut App) {
    // Updating through Theme keeps component tokens and Base controls in sync.
    Theme::update(cx, |theme| {
        let dark = theme.mode == ThemeMode::Dark;
        let c = |name| colors::color(name, dark);
        theme.font_size = px(13.);
        theme.radius = px(4.);
        theme.background = c("surface");
        theme.foreground = c("text");
        theme.border = c("border");
        theme.input = c("border-strong");
        theme.ring = c("focus");
        theme.muted_foreground = c("text-muted");
        theme.secondary = c("surface-toolbar");
        theme.secondary_foreground = c("text");
        theme.secondary_hover = c("surface-hover");
        theme.secondary_active = c("surface-selected");
        theme.accent = c("surface-selected");
        theme.accent_foreground = c("text");
        theme.primary = c("primary");
        theme.primary_hover = c("primary-hover");
        theme.primary_active = c("primary-active");
        theme.primary_foreground = c("primary-text");
        theme.button = c("surface");
        theme.button_hover = c("surface-hover");
        theme.button_active = c("surface-selected");
        theme.button_foreground = c("text");
        theme.button_primary = c("primary");
        theme.button_primary_hover = c("primary-hover");
        theme.button_primary_active = c("primary-active");
        theme.button_primary_foreground = c("primary-text");
        theme.button_secondary = c("surface-toolbar");
        theme.button_secondary_hover = c("surface-hover");
        theme.button_secondary_active = c("surface-selected");
        theme.button_secondary_foreground = c("text");
        theme.danger = c("error");
        theme.button_danger = c("danger");
        theme.button_danger_hover = c("danger-hover");
        theme.button_danger_active = c("danger");
        theme.button_danger_foreground = c("danger-text");
        theme.success = c("success");
        theme.warning = c("warning");
        theme.link = c("accent");
        theme.link_hover = c("accent");
        theme.link_active = c("accent");
        theme.popover = c("surface");
        theme.popover_foreground = c("text");
        theme.colors.list = c("surface");
        theme.list_hover = c("surface-hover");
        theme.list_active = c("surface-selected");
        theme.list_active_border = c("focus");
        theme.selection = c("surface-selected");
        theme.scrollbar_thumb = c("border-strong");
        theme.scrollbar_thumb_hover = c("graphic");
    });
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
        let row_weights = self.row_fractions.unwrap_or(rows);
        let visible_rows = [
            self.visible[0] || self.visible[1],
            self.visible[2],
            self.visible[3] || self.visible[4],
        ];
        let rows = visible_fractions(row_weights, visible_rows);
        let top = self.column_fractions[0].unwrap_or(top);
        let bottom = self.column_fractions[1].unwrap_or(bottom);
        let top = visible_fractions([top, 1. - top], [self.visible[0], self.visible[1]]);
        let bottom = visible_fractions([bottom, 1. - bottom], [self.visible[3], self.visible[4]]);
        let id =
            |name| ElementId::Name(SharedString::from(format!("{name}-{}", self.layout_epoch)));
        let mut group = v_resizable(id("rows")).on_resize(cx.listener(
            move |this, state: &Entity<ResizableState>, _, cx| {
                let sizes = state
                    .read(cx)
                    .sizes()
                    .iter()
                    .map(|size| size.as_f32())
                    .collect::<Vec<_>>();
                if let Some(fractions) = resized_rows(row_weights, visible_rows, &sizes) {
                    this.row_fractions = Some(fractions);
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
                        .size(size.width * top[0])
                        .size_range(px(220.)..Pixels::MAX)
                        .child(self.preview_panel(cx)),
                );
            }
            if self.visible[1] {
                pair = pair.child(
                    resizable_panel()
                        .size(size.width * top[1])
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
                        .size(size.width * bottom[0])
                        .size_range(px(220.)..Pixels::MAX)
                        .child(self.tags(cx)),
                );
            }
            if self.visible[4] {
                pair = pair.child(
                    resizable_panel()
                        .size(size.width * bottom[1])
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
    pub(super) fn reload_date(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.date_synced = self
            .selected()
            .and_then(|item| item["manualDate"].as_str())
            .unwrap_or("")
            .to_owned();
        self.date_context = self.snapshot.clone();
        self.date_dirty = false;
        self.pending_date = None;
        self.set_value("date", self.date_synced.clone(), window, cx);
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

#[cfg(test)]
mod tests {
    use super::{resized_rows, visible_fractions};

    #[test]
    fn visible_panels_fill_their_container() {
        assert_eq!(visible_fractions([0.6, 0.4], [true, false]), [1., 0.]);
        assert_eq!(visible_fractions([0.6, 0.4], [false, true]), [0., 1.]);
        for mask in 0..8 {
            let visible = std::array::from_fn(|index| mask & (1 << index) != 0);
            let fractions = visible_fractions([0.5, 0.2, 0.3], visible);
            let expected = if mask == 0 { 0. } else { 1. };
            assert!((fractions.iter().sum::<f32>() - expected).abs() < 0.0001);
            for (fraction, shown) in fractions.into_iter().zip(visible) {
                assert_eq!(fraction > 0., shown);
            }
        }
    }

    #[test]
    fn resizing_visible_rows_preserves_hidden_row_and_original_indices() {
        let visible = [true, false, true];
        let rows = resized_rows([0.5, 0.2, 0.3], visible, &[100., 300.]).unwrap();
        for (actual, expected) in rows.into_iter().zip([0.2, 0.2, 0.6]) {
            assert!((actual - expected).abs() < 0.0001);
        }
        assert_eq!(visible_fractions(rows, visible), [0.25, 0., 0.75]);
        assert_eq!(
            resized_rows(rows, [false, true, false], &[400.]),
            Some(rows)
        );
        assert_eq!(resized_rows(rows, visible, &[100.]), None);
    }
}
