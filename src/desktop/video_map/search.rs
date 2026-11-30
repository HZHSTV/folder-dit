use super::*;
use crate::controller::video_map::{MapSearchRequest, MapSearchResult};

fn search_error_message(error: String, english: bool) -> String {
    if !english {
        return error;
    }
    if let Some(key) = error.strip_prefix("未知搜索条件：") {
        return format!("Unknown search qualifier “{key}”.");
    }
    if let Some(detail) = error.strip_prefix("搜索条件 ") {
        if let Some(key) = detail.strip_suffix(" 缺少值") {
            return format!("Enter a value for “{key}”.");
        }
        if let Some((key, value)) = detail.split_once(" 的值无效：") {
            return format!("“{value}” is an invalid value for “{key}”.");
        }
    }
    match error.as_str() {
        "搜索语法过长或包含控制字符" => {
            "The search is too long or contains a control character."
        }
        "搜索条件过长" => "The search term is too long.",
        "搜索表达式无效" => "The search expression is invalid.",
        "引号位置无效" => "Place quotes around a complete search term or qualifier value.",
        "搜索中的引号未闭合" => "Add the closing quote.",
        "引号后需要空格或结束" => "Add a space after the quoted term.",
        "搜索表达式最多包含 64 个节点" => {
            "The search expression can contain up to 64 nodes."
        }
        "搜索表达式最多包含 64 个节点和 8 层嵌套" | "搜索表达式过于复杂" => {
            "Simplify the expression to at most 64 nodes and eight nesting levels."
        }
        "搜索括号未闭合" => "Add the closing parenthesis.",
        "搜索表达式缺少条件" => "The search expression needs another condition.",
        "搜索表达式中的日期范围无效" => "Enter a valid date range.",
        "时长筛选范围必须为非负数，且最小值不能大于最大值" => {
            "Use a nonnegative duration range with the minimum first."
        }
        "帧率筛选范围必须为非负数，且最小值不能大于最大值" => {
            "Use a nonnegative frame rate range with the minimum first."
        }
        "视频编码筛选条件过长" => "The codec name is too long.",
        _ => return error,
    }
    .into()
}

/// Keep the displayed query separate from the draft and submitted proposal.
/// Only matches from the current host snapshot may filter this map's media.
#[derive(Default)]
pub(super) struct MapSearch {
    pub(super) applied: String,
    pub(super) matches: Option<HashSet<String>>,
    pub(super) error: Option<String>,
    revision: String,
    proposal: Option<String>,
    serial: u64,
    submitted: bool,
    refresh_failed: bool,
}

impl MapSearch {
    pub(super) fn update_revision(&mut self, revision: &str) {
        if self.revision != revision {
            self.revision = revision.into();
            self.matches = None;
            self.submitted = false;
            self.refresh_failed = false;
        }
    }

    fn submit(&mut self, query: String) {
        self.serial = self.serial.wrapping_add(1);
        self.error = None;
        self.submitted = false;
        self.refresh_failed = false;
        if query.is_empty() {
            self.proposal = None;
            self.applied.clear();
            self.matches = None;
        } else {
            self.proposal = Some(query);
        }
    }

    fn request(&self, generation: u64) -> Option<MapSearchRequest> {
        if self.submitted || self.refresh_failed {
            return None;
        }
        let query = self.proposal.as_ref().or_else(|| {
            (!self.applied.is_empty() && self.matches.is_none()).then_some(&self.applied)
        })?;
        Some(MapSearchRequest {
            serial: self.serial,
            query: query.clone(),
            generation,
            revision: self.revision.clone(),
        })
    }

    /// Returns whether a successful explicit submission requested a new camera fit.
    pub(super) fn accept(
        &mut self,
        result: MapSearchResult,
        generation: Option<u64>,
    ) -> Option<bool> {
        if !self.submitted
            || Some(result.request.generation) != generation
            || result.request.revision != self.revision
            || result.request.serial != self.serial
            || &result.request.query != self.proposal.as_ref().unwrap_or(&self.applied)
        {
            return None;
        }
        if result
            .matches
            .as_ref()
            .is_err_and(|error| error == crate::model::STALE_MAP_SEARCH)
        {
            // Retain the proposal while the host publishes its newer map revision.
            return None;
        }
        self.submitted = false;
        let proposed = self.proposal.take();
        match result.matches {
            Ok(matches) => {
                self.matches = Some(matches);
                if let Some(query) = proposed {
                    self.applied = query;
                    return Some(true);
                }
            }
            Err(error) => {
                self.error = Some(error);
                self.refresh_failed = proposed.is_none();
            }
        }
        Some(false)
    }
}

impl VideoMapView {
    pub(super) fn dispatch_search(&mut self) {
        if let Some(request) = self.project_generation.and_then(|g| self.search.request(g)) {
            match self.controller.search(request) {
                Ok(sent) => self.search.submitted = sent,
                Err(error) => {
                    self.search.error = Some(error);
                    self.search.refresh_failed = true;
                }
            }
        }
    }

    fn apply_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_search_completion(cx);
        let draft = self.search_input.read(cx).value().trim().to_owned();
        self.cancel_gesture(window, cx);
        self.search.submit(draft);
        if self.search.proposal.is_none() {
            self.sync_applied_hint(cx);
            self.fit_after_filter = true;
            self.error = None;
            self.rebuild();
        } else {
            self.dispatch_search();
        }
        cx.notify();
    }

    pub(super) fn search_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.search_is_composing(window, cx) {
            self.apply_search(window, cx);
        }
    }

    pub(super) fn sync_applied_hint(&mut self, cx: &mut Context<Self>) {
        let show = !self.search.applied.is_empty()
            && self.search_input.read(cx).value().trim() != self.search.applied;
        if show != self.show_applied_search {
            self.show_applied_search = show;
            cx.notify();
        }
    }

    pub(super) fn search_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let syntax_label = self.t("Search syntax", "搜索语法");
        div()
            .v_flex()
            .flex_none()
            .px_3()
            .py_1()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        div().flex_1().min_w(rems(9.)).child(self.completion_field(
                            self.t("Search Video Map", "搜索视频地图"), cx
                        )),
                    )
                    .child(
                        Button::new("map-search")
                            .small()
                            .label(self.t("Search", "搜索"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.apply_search(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("clear-map-search")
                            .small()
                            .ghost()
                            .label(self.t("Clear search", "清除搜索"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.search_input
                                    .update(cx, |input, cx| input.set_value("", window, cx));
                                this.apply_search(window, cx);
                            })),
                    )
                    .child(
                        Button::new("map-search-help")
                            .small()
                            .ghost()
                            .label(syntax_label)
                            .choice(self.search_help)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.search_help = !this.search_help;
                                cx.notify();
                            })),
                    ),
            )
            .when(self.search_help, |view| {
                let precedence = self.t(
                    "Use NOT to exclude, AND to match both conditions, and OR to match either. They apply in that order. Use parentheses to group conditions.",
                    "NOT 排除条件，AND 同时匹配两个条件，OR 匹配任一条件，按此顺序计算。可使用括号分组。",
                );
                let example = self.t(
                    "NOT tag:\"Archive\" AND (tag:\"Interview\" OR duration:>=60)",
                    "NOT tag:\"存档\" AND (tag:\"采访\" OR duration:>=60)",
                );
                let qualifiers = self.t(
                    "Search by path or display name, or use type, duration, fps, resolution, codec, audio, classified, tag, and date qualifiers.",
                    "可搜索路径或显示名称，也可使用 type、duration、fps、resolution、codec、audio、classified、tag 和 date 条件。",
                );
                view.children([("map-search-precedence", precedence), ("map-search-example", example), ("map-search-qualifiers", qualifiers)]
                    .map(|(id, text)| div().id(id).role(Role::Paragraph).aria_label(text).text_xs().child(text)))
            })
            .when(self.show_applied_search, |view| {
                let label = format!("{} · {}", self.t("Applied search", "已应用的搜索"), self.search.applied);
                view.child(div().id("map-applied-query").role(Role::Paragraph).aria_label(label.clone()).text_xs().child(label))
            })
            .when_some(self.search.error.clone(), |view, error| {
                let error = search_error_message(error, self.english);
                view.child(
                    div()
                        .id("map-search-error")
                        .role(Role::Alert)
                        .aria_label(error.clone())
                        .aria_live(accesskit::Live::Assertive)
                        .text_color(cx.theme().danger)
                        .child(error),
                )
            })
    }
}

impl SearchCompletionView for VideoMapView {
    fn query_input(&self) -> &Entity<InputState> {
        &self.search_input
    }
    fn completion(&self) -> &CompletionState {
        &self.search_completion
    }
    fn source_and_completion(&mut self) -> (&serde_json::Value, &mut CompletionState) {
        let project = self
            .project_state
            .as_ref()
            .map(|envelope| &envelope["state"])
            .unwrap_or(&serde_json::Value::Null);
        (project, &mut self.search_completion)
    }
    fn completion_visible(&self) -> bool {
        self.active && self.controller.is_project()
    }
    fn completion_english(&self) -> bool {
        self.english
    }
}

#[cfg(test)]
mod tests {
    use super::{MapSearch, MapSearchResult, search_error_message};
    use std::collections::HashSet;

    #[test]
    fn search_diagnostics_preserve_literal_values_in_both_languages() {
        let diagnostic = "搜索条件 type 的值无效：示例:AND";
        assert_eq!(search_error_message(diagnostic.into(), false), diagnostic);
        assert_eq!(
            search_error_message(diagnostic.into(), true),
            "“示例:AND” is an invalid value for “type”."
        );
        assert_eq!(
            search_error_message("External error".into(), true),
            "External error"
        );
    }

    #[test]
    fn proposals_refreshes_and_clears_ignore_late_map_search_responses() {
        let mut search = MapSearch::default();
        search.update_revision("r1");
        search.submit("tag:Wide".into());
        let first = search.request(7).unwrap();
        search.submitted = true;
        let matched = || Ok(HashSet::from(["media:4".to_owned()]));
        let result = |request, matches| MapSearchResult { request, matches };
        assert_eq!(search.accept(result(first, matched()), Some(7)), Some(true));
        assert!(search.request(7).is_none());

        search.submit("unknown:thing".into());
        let invalid = search.request(7).unwrap();
        search.submitted = true;
        assert_eq!(
            search.accept(result(invalid, Err("invalid".into())), Some(7)),
            Some(false)
        );
        assert_eq!(search.applied, "tag:Wide");
        assert_eq!(search.matches, matched().ok());

        search.update_revision("r2");
        assert!(search.matches.is_none());
        let obsolete = search.request(7).unwrap();
        search.submitted = true;
        search.update_revision("r3");
        let latest = search.request(7).unwrap();
        search.submitted = true;
        assert_eq!(search.accept(result(obsolete, matched()), Some(7)), None);
        assert_eq!(
            search.accept(result(latest.clone(), matched()), Some(8)),
            None
        );
        assert!(search.matches.is_none());
        search.submit(String::new());
        assert_eq!(search.accept(result(latest, matched()), Some(7)), None);
        assert!(search.applied.is_empty() && search.matches.is_none());
        assert!(search.request(7).is_none());
    }
}
