use super::*;
use crate::search_query::suggestions::{Suggestion, suggest};
use gpui_component::input::{self, RopeExt as _};

#[derive(Clone, PartialEq)]
struct CompletionContext {
    text: String,
    caret: usize,
    project: Value,
    rules: Value,
}

#[derive(Default)]
pub(super) struct CompletionState {
    context: Option<CompletionContext>,
    items: Vec<Suggestion>,
    selected: usize,
    scroll: ScrollHandle,
}

impl CompletionState {
    fn refresh(&mut self, context: CompletionContext, rules: &[Value]) -> bool {
        if self.context.as_ref() == Some(&context) {
            return false;
        }
        self.items = suggest(&context.text, context.caret, rules);
        self.context = Some(context);
        self.selected = 0;
        self.scroll.scroll_to_item(0);
        true
    }

    pub(super) fn dismiss(&mut self) {
        // Retain the context so polling cannot reopen an explicitly closed popup.
        self.items.clear();
    }

    pub(super) fn reset(&mut self) {
        self.context = None;
        self.items.clear();
        self.selected = 0;
    }
}

impl Desktop {
    fn search_completion_context(&self, cx: &App) -> CompletionContext {
        CompletionContext {
            text: self.value("search", cx),
            caret: self.inputs["search"].read(cx).cursor(),
            project: self.state()["projectGeneration"].clone(),
            rules: self.state()["rulesRevision"].clone(),
        }
    }

    pub(super) fn dismiss_search_completion(&mut self, cx: &App) {
        self.search_completion.context = Some(self.search_completion_context(cx));
        self.search_completion.dismiss();
    }

    pub(super) fn search_is_composing(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.inputs["search"].update(cx, |input, cx| {
            input.marked_text_range(window, cx).is_some()
        })
    }

    pub(super) fn refresh_search_completion(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let input = self.inputs["search"].clone();
        let focused = input.read(cx).focus_handle(cx).is_focused(window);
        let composing = focused && self.search_is_composing(window, cx);
        if composing {
            let changed = !self.search_completion.items.is_empty();
            self.search_completion.reset();
            return changed;
        }
        if !focused || self.panel.is_some() || self.menu.is_some() || !self.visible[1] {
            let changed = !self.search_completion.items.is_empty();
            self.search_completion.dismiss();
            return changed;
        }
        let context = self.search_completion_context(cx);
        let rules = &self.snapshot["state"]["rules"];
        self.search_completion.refresh(
            context,
            rules.as_array().map(Vec::as_slice).unwrap_or_default(),
        )
    }

    fn choose_search_completion(
        &mut self,
        expected: &CompletionContext,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refresh_search_completion(window, cx);
        // A rendered row must never replace a newer draft or restore an old caret.
        if self.search_completion.context.as_ref() != Some(expected) {
            return;
        }
        let Some(item) = self.search_completion.items.get(index).cloned() else {
            return;
        };
        self.inputs["search"].update(cx, |input, cx| {
            // EntityInputHandler replaces UTF-16 ranges; the rope's caret offset below is UTF-8.
            input.replace_text_in_range(
                Some(0..expected.text.encode_utf16().count()),
                &item.value,
                window,
                cx,
            );
            let position = input.text().offset_to_position(item.caret);
            input.set_cursor_position(position, window, cx);
        });
        self.refresh_search_completion(window, cx);
        if !item.continue_completion {
            self.search_completion.dismiss();
        }
        cx.notify();
    }

    fn move_search_completion(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refresh_search_completion(window, cx);
        let count = self.search_completion.items.len();
        if count == 0 {
            cx.propagate();
            return;
        }
        self.search_completion.selected = if forward {
            (self.search_completion.selected + 1) % count
        } else {
            (self.search_completion.selected + count - 1) % count
        };
        self.search_completion
            .scroll
            .scroll_to_item(self.search_completion.selected);
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn search_input(&self, cx: &Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        div()
            .relative()
            .flex_1()
            .min_w_0()
            // Input key bindings dispatch actions before raw KeyDown events.
            .capture_action(cx.listener(|this, _: &input::MoveDown, window, cx| {
                this.move_search_completion(true, window, cx)
            }))
            .capture_action(cx.listener(|this, _: &input::MoveUp, window, cx| {
                this.move_search_completion(false, window, cx)
            }))
            .capture_action(cx.listener(|this, _: &input::Enter, window, cx| {
                this.refresh_search_completion(window, cx);
                if !this.search_completion.items.is_empty() {
                    if let Some(context) = this.search_completion.context.clone() {
                        this.choose_search_completion(
                            &context,
                            this.search_completion.selected,
                            window,
                            cx,
                        );
                    }
                    cx.stop_propagation();
                } else {
                    cx.propagate();
                }
            }))
            .capture_action(cx.listener(|this, _: &input::Escape, window, cx| {
                this.refresh_search_completion(window, cx);
                if this.search_completion.items.is_empty() {
                    cx.propagate();
                } else {
                    this.search_completion.dismiss();
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(
                Input::new(&self.inputs["search"])
                    .aria_label(self.t("Search media", "搜索素材"))
                    .small(),
            )
            .child(
                canvas(
                    move |bounds, _, cx| {
                        entity.update(cx, |this, cx| {
                            if this.search_bounds != bounds {
                                this.search_bounds = bounds;
                                cx.notify();
                            }
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
    }

    pub(super) fn search_popup(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let completion = &self.search_completion;
        if completion.items.is_empty()
            || self.panel.is_some()
            || self.menu.is_some()
            || !self.visible[1]
        {
            return None;
        }
        let expected = completion.context.as_ref()?;
        let mut list = div()
            .id("search-suggestions")
            .v_flex()
            .w(self.search_bounds.size.width)
            .max_h(rems(272. / 16.))
            .overflow_y_scroll()
            .track_scroll(&completion.scroll)
            .occlude()
            .p_1()
            .gap_1()
            .bg(cx.theme().popover)
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .shadow_md()
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                if !this.search_bounds.contains(&event.position) {
                    this.search_completion.dismiss();
                    cx.notify();
                }
            }));
        for (index, item) in completion.items.iter().enumerate() {
            let expected = expected.clone();
            list = list.child(
                div()
                    .id(("search-suggestion", index))
                    .v_flex()
                    .flex_none()
                    .px_3()
                    .py_2()
                    .gap_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .when(completion.selected == index, |row| {
                        row.bg(cx.theme().accent)
                    })
                    .hover(|row| row.bg(cx.theme().accent))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            window.prevent_default();
                            this.choose_search_completion(&expected, index, window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .text_size(rems(12. / 16.))
                            .truncate()
                            .child(item.label.clone()),
                    )
                    .child(
                        div()
                            .text_size(rems(10. / 16.))
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(if item.context.is_empty() {
                                self.t(item.hint.0, item.hint.1).to_owned()
                            } else {
                                item.context.clone()
                            }),
                    ),
            );
        }
        // Render at the workspace root so the library's scrolling clip cannot hide it.
        Some(
            anchored()
                .position(self.search_bounds.bottom_left())
                .offset(point(px(0.), px(4.)))
                .snap_to_window_with_margin(px(8.))
                .child(list)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{CompletionContext, CompletionState};
    use serde_json::json;

    #[test]
    fn dismissed_popup_survives_refocus_but_refreshes_for_changed_context() {
        let context = CompletionContext {
            text: "co".into(),
            caret: 2,
            project: json!(1),
            rules: json!("a"),
        };
        let mut completion = CompletionState::default();
        assert!(completion.refresh(context.clone(), &[]));
        assert!(!completion.items.is_empty());
        completion.dismiss();
        // Repeated hidden polls and refocus all retain the dismissed draft.
        completion.dismiss();
        assert!(!completion.refresh(context.clone(), &[]));
        assert!(completion.items.is_empty());
        for changed in [
            CompletionContext {
                text: "cod".into(),
                caret: 3,
                ..context.clone()
            },
            CompletionContext {
                caret: 1,
                ..context.clone()
            },
            CompletionContext {
                project: json!(2),
                ..context.clone()
            },
            CompletionContext {
                rules: json!("b"),
                ..context.clone()
            },
        ] {
            completion.dismiss();
            assert!(completion.refresh(changed, &[]));
            assert!(!completion.items.is_empty());
        }
    }
}
