//! Native rendering of the web workspace's five panels and layout presets.
use super::*;

const ROW_MINIMUMS: [f32; 3] = [200., 124., 140.];
const COLUMN_MINIMUM: f32 = 220.;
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

fn fitted_fractions<const N: usize>(
    fractions: [f32; N],
    visible: [bool; N],
    minimums: [f32; N],
) -> [f32; N] {
    let mut fitted = visible_fractions(fractions, visible);
    let minimums = std::array::from_fn::<_, N, _>(|i| if visible[i] { minimums[i] } else { 0. });
    for i in 0..N {
        fitted[i] = fitted[i].max(minimums[i]);
    }
    let overflow = fitted.iter().sum::<f32>() - 1.;
    let slack: f32 = (0..N).map(|i| fitted[i] - minimums[i]).sum();
    if overflow > 0. && slack > 0. {
        for i in 0..N {
            fitted[i] -= overflow.min(slack) * (fitted[i] - minimums[i]) / slack;
        }
    }
    fitted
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

pub(super) fn apply_theme(cx: &mut App, ui_scale: f32) {
    // Updating through Theme keeps component tokens and Base controls in sync.
    Theme::update(cx, |theme| {
        let dark = theme.mode == ThemeMode::Dark;
        let c = |name| colors::color(name, dark);
        // GPUI Kit's root plugin applies this font size to the window's rem size.
        theme.font_size = px(16. * ui_scale);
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
    fn compact_workspace(&self, window: &Window) -> bool {
        let size = window.viewport_size();
        let minimum_height = ROW_MINIMUMS
            .iter()
            .enumerate()
            .filter_map(|(i, height)| {
                let shown = match i {
                    0 => self.visible[0] || self.visible[1],
                    1 => self.visible[2],
                    _ => self.visible[3] || self.visible[4],
                };
                shown.then_some(height * self.ui_scale)
            })
            .sum::<f32>();
        size.width.as_f32() < 900. * self.ui_scale
            || size.height.as_f32() < 620. * self.ui_scale
            || self
                .workspace_size
                .is_some_and(|size| size.height.as_f32() < minimum_height)
    }

    pub(super) fn layout_controls(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        if self.compact_workspace(window) {
            let message = self.t(
                "Panels are stacked to fit this window. Enlarge the window or reduce UI scale to adjust their dividers.",
                "面板已纵向排列以适应此窗口。请放大窗口或降低界面缩放比例，再调整面板分隔线。",
            );
            return div().v_flex().gap_4().child(
                div()
                    .id("stacked-layout-help")
                    .role(Role::Paragraph)
                    .aria_label(message)
                    .child(message),
            );
        }
        let (base, top, bottom) = match self.preset {
            1 => ([0.68, 0.12, 0.20], 0.68, 0.58),
            2 => ([0.40, 0.12, 0.48], 0.45, 0.70),
            _ => ([0.56, 0.16, 0.28], 0.50, 0.58),
        };
        let weights = self.row_fractions.unwrap_or(base);
        let visible = [
            self.visible[0] || self.visible[1],
            self.visible[2],
            self.visible[3] || self.visible[4],
        ];
        let active: Vec<_> = (0..3).filter(|i| visible[*i]).collect();
        let size = self.workspace_size.unwrap_or(window.viewport_size());
        let height = size.height.as_f32().max(1.);
        let minimum = ROW_MINIMUMS.map(|size| size * self.ui_scale / height);
        let rows = fitted_fractions(weights, visible, minimum);
        let mut content = div().v_flex().gap_4().child(self.t(
            "Adjust panels without dragging. Each button changes the boundary by 1%.",
            "无需拖动即可调整面板。每次点击将分隔线移动 1%。",
        ));
        for pair in active.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let name = [
                self.t("Preview and library", "预览与素材管理"),
                self.t("Media strip", "素材串"),
                self.t("Classification and information", "分类与素材信息"),
            ][a];
            let mut row = div().h_flex().flex_wrap().gap_2().child(
                div()
                    .flex_1()
                    .child(format!("{name}: {:.0}%", rows[a] * 100.)),
            );
            for (key, label, delta) in [
                ("less", self.t("Smaller", "缩小"), -0.01_f32),
                ("more", self.t("Larger", "放大"), 0.01),
            ] {
                let lower = minimum[a] - rows[a];
                let upper = rows[b] - minimum[b];
                let movement = if lower <= upper {
                    delta.clamp(lower, upper)
                } else {
                    0.
                };
                row = row.child(
                    Button::new(SharedString::from(format!("row-{a}-{key}")))
                        .label(label)
                        .accessibility_label(format!("{name}: {label}"))
                        .disabled(movement.abs() < 0.0001 || movement.signum() != delta.signum())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let mut next = rows;
                            next[a] += movement;
                            next[b] -= movement;
                            let sizes: Vec<_> =
                                (0..3).filter(|i| visible[*i]).map(|i| next[i]).collect();
                            this.row_fractions = resized_rows(weights, visible, &sizes);
                            this.layout_epoch += 1;
                            cx.notify();
                        })),
                );
            }
            content = content.child(row);
        }
        let minimum = (COLUMN_MINIMUM * self.ui_scale / size.width.as_f32().max(1.)).min(0.5);
        for (index, name, initial, shown) in [
            (
                0,
                self.t("Preview width", "预览宽度"),
                top,
                self.visible[0] && self.visible[1],
            ),
            (
                1,
                self.t("Classification width", "分类宽度"),
                bottom,
                self.visible[3] && self.visible[4],
            ),
        ] {
            if !shown {
                continue;
            }
            let fraction = self.column_fractions[index]
                .unwrap_or(initial)
                .clamp(minimum, 1. - minimum);
            let mut row = div().h_flex().flex_wrap().gap_2().child(
                div()
                    .flex_1()
                    .child(format!("{name}: {:.0}%", fraction * 100.)),
            );
            for (key, label, delta) in [
                ("less", self.t("Smaller", "缩小"), -0.01),
                ("more", self.t("Larger", "放大"), 0.01),
            ] {
                let next = (fraction + delta).clamp(minimum, 1. - minimum);
                row = row.child(
                    Button::new(SharedString::from(format!("column-{index}-{key}")))
                        .label(label)
                        .accessibility_label(format!("{name}: {label}"))
                        .disabled((next - fraction).abs() < 0.0001)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.column_fractions[index] = Some(next);
                            this.layout_epoch += 1;
                            cx.notify();
                        })),
                );
            }
            content = content.child(row);
        }
        content
    }

    pub(super) fn heading(&self, title: impl Into<SharedString>, cx: &App) -> Div {
        div()
            .h_flex()
            .flex_none()
            .min_h(rems(36. / 16.))
            .px_3()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .font_weight(FontWeight::SEMIBOLD)
            .child(title.into())
    }
    pub(super) fn workspace(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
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
        let size = self.workspace_size.unwrap_or(window.viewport_size());
        // At enlarged interface sizes, stack panels and scroll the workspace.
        // Fit the preview to the viewport instead of doubling its outer height.
        if self.compact_workspace(window) {
            let available = size.height.as_f32().max(320.);
            let preview_height =
                available.max((if self.range_open { 330. } else { 260. }) * self.ui_scale);
            let library_height = available.max(300. * self.ui_scale);
            return div()
                .id("compact-workspace")
                .size_full()
                .overflow_y_scroll()
                .v_flex()
                .gap_2()
                .when(self.visible[0], |view| {
                    view.child(
                        div()
                            .h(px(preview_height))
                            .flex_none()
                            .child(self.preview_panel(cx)),
                    )
                })
                .when(self.visible[1], |view| {
                    view.child(
                        div()
                            .h(px(library_height))
                            .flex_none()
                            .child(self.library(cx)),
                    )
                })
                .when(self.visible[2], |view| {
                    view.child(
                        div()
                            .h(rems(136. / 16.))
                            .flex_none()
                            .child(self.filmstrip(cx)),
                    )
                })
                .when(self.visible[3], |view| {
                    view.child(
                        div()
                            .h(px(available.max(240. * self.ui_scale)))
                            .flex_none()
                            .child(self.tags(cx)),
                    )
                })
                .when(self.visible[4], |view| {
                    view.child(
                        div()
                            .h(px(available.max(240. * self.ui_scale)))
                            .flex_none()
                            .child(self.metadata(cx)),
                    )
                })
                .into_any_element();
        }
        let height = size.height.max(px(1.));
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
        let rows = fitted_fractions(
            row_weights,
            visible_rows,
            ROW_MINIMUMS.map(|size| size * self.ui_scale / height.as_f32()),
        );
        let top = self.column_fractions[0].unwrap_or(top);
        let bottom = self.column_fractions[1].unwrap_or(bottom);
        let column_minimum =
            (COLUMN_MINIMUM * self.ui_scale / size.width.as_f32().max(1.)).min(0.5);
        let top = fitted_fractions(
            [top, 1. - top],
            [self.visible[0], self.visible[1]],
            [column_minimum; 2],
        );
        let bottom = fitted_fractions(
            [bottom, 1. - bottom],
            [self.visible[3], self.visible[4]],
            [column_minimum; 2],
        );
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
                        .size_range(px(COLUMN_MINIMUM * self.ui_scale)..Pixels::MAX)
                        .child(self.preview_panel(cx)),
                );
            }
            if self.visible[1] {
                pair = pair.child(
                    resizable_panel()
                        .size(size.width * top[1])
                        .size_range(px(COLUMN_MINIMUM * self.ui_scale)..Pixels::MAX)
                        .child(self.library(cx)),
                );
            }
            group = group.child(
                resizable_panel()
                    .size(height * rows[0])
                    .size_range(px(ROW_MINIMUMS[0] * self.ui_scale)..Pixels::MAX)
                    .child(pair),
            );
        }
        if self.visible[2] {
            group = group.child(
                resizable_panel()
                    .size(height * rows[1])
                    .size_range(px(ROW_MINIMUMS[1] * self.ui_scale)..Pixels::MAX)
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
                        .size_range(px(COLUMN_MINIMUM * self.ui_scale)..Pixels::MAX)
                        .child(self.tags(cx)),
                );
            }
            if self.visible[4] {
                pair = pair.child(
                    resizable_panel()
                        .size(size.width * bottom[1])
                        .size_range(px(COLUMN_MINIMUM * self.ui_scale)..Pixels::MAX)
                        .child(self.metadata(cx)),
                );
            }
            group = group.child(
                resizable_panel()
                    .size(height * rows[2])
                    .size_range(px(ROW_MINIMUMS[2] * self.ui_scale)..Pixels::MAX)
                    .child(pair),
            );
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
            let stride = self.strip_item_stride();
            let x = position as f32 * stride;
            let next = if x < left {
                x
            } else if x + stride > left + width {
                (x + stride - width).max(0.)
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
    use super::{COLUMN_MINIMUM, ROW_MINIMUMS, fitted_fractions, resized_rows, visible_fractions};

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
        // Reduced content height (for example a warning banner) must not make
        // the size dialog report proportions the rendered panels will clamp.
        for (height, scale) in [(500., 1.), (700., 1.25), (1000., 2.)] {
            for visible in [[true; 3], [true, false, true]] {
                let minimums = ROW_MINIMUMS.map(|size| size * scale / height);
                let rows = fitted_fractions([0.68, 0.12, 0.20], visible, minimums);
                assert!((rows.iter().sum::<f32>() - 1.).abs() < 0.0001);
                for i in 0..3 {
                    if visible[i] {
                        assert!(rows[i] * height + 0.001 >= ROW_MINIMUMS[i] * scale);
                    } else {
                        assert_eq!(rows[i], 0.);
                    }
                }
            }
        }
        for (width, scale) in [(901., 1.), (1801., 2.)] {
            let columns =
                fitted_fractions([0.9, 0.1], [true; 2], [COLUMN_MINIMUM * scale / width; 2]);
            assert!(columns[1] * width + 0.001 >= COLUMN_MINIMUM * scale);
            assert!((columns.iter().sum::<f32>() - 1.).abs() < 0.0001);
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
