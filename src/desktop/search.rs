use super::*;
use crate::search_query::suggestions::{Suggestion, suggest};
use gpui_component::input::{self, RopeExt as _};

#[derive(Clone, PartialEq)]
pub(super) struct CompletionContext {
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
    bounds: Bounds<Pixels>,
    composing: bool,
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
        self.composing = false;
    }

    pub(super) fn reset(&mut self) {
        self.context = None;
        self.items.clear();
        self.selected = 0;
        self.composing = false;
    }

    fn start_composition(&mut self) {
        self.reset();
        self.composing = true;
    }

    fn consume_composition_enter(&mut self, marked: bool) -> bool {
        if !marked && !self.composing {
            return false;
        }
        self.reset();
        true
    }
}

/// The Library and Video Map have separate drafts and popup state, and share
/// keyboard, pointer, composition, and caret handling.
pub(super) trait SearchCompletionView: Sized + 'static {
    fn query_input(&self) -> &Entity<InputState>;
    fn completion(&self) -> &CompletionState;
    fn source_and_completion(&mut self) -> (&Value, &mut CompletionState);
    fn completion_visible(&self) -> bool;
    fn completion_english(&self) -> bool;

    fn completion_mut(&mut self) -> &mut CompletionState {
        self.source_and_completion().1
    }

    fn search_completion_context(&mut self, cx: &App) -> CompletionContext {
        let text = self.query_input().read(cx).value().to_string();
        let caret = self.query_input().read(cx).cursor();
        let source = self.source_and_completion().0;
        CompletionContext {
            text,
            caret,
            project: source["projectGeneration"].clone(),
            rules: source["rulesRevision"].clone(),
        }
    }

    fn dismiss_search_completion(&mut self, cx: &App) {
        let context = self.search_completion_context(cx);
        self.completion_mut().context = Some(context);
        self.completion_mut().dismiss();
    }

    fn search_is_composing(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.query_input().update(cx, |input, cx| {
            input.marked_text_range(window, cx).is_some()
        })
    }

    fn refresh_search_completion(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let input = self.query_input().clone();
        let focused = input.read(cx).focus_handle(cx).is_focused(window);
        let composing = focused && self.search_is_composing(window, cx);
        if composing {
            let changed = !self.completion().items.is_empty();
            self.completion_mut().start_composition();
            return changed;
        }
        if self.completion().composing {
            // A commit updates the text before AppKit forwards its confirming
            // Enter. Retain the guard through this input event.
            let view = cx.weak_entity();
            window.on_next_frame(move |window, cx| {
                let _ = view.update(cx, |this, cx| {
                    if !this.search_is_composing(window, cx) {
                        this.completion_mut().composing = false;
                    }
                });
            });
        }
        if !focused || !self.completion_visible() {
            let changed = !self.completion().items.is_empty();
            self.completion_mut().dismiss();
            return changed;
        }
        let context = self.search_completion_context(cx);
        let (source, completion) = self.source_and_completion();
        let rules = &source["rules"];
        completion.refresh(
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
        if self.completion().context.as_ref() != Some(expected) {
            return;
        }
        let Some(item) = self.completion().items.get(index).cloned() else {
            return;
        };
        self.query_input().update(cx, |input, cx| {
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
            self.completion_mut().dismiss();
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
        let count = self.completion().items.len();
        if count == 0 {
            cx.propagate();
            return;
        }
        let completion = self.completion_mut();
        completion.selected = if forward {
            (completion.selected + 1) % count
        } else {
            (completion.selected + count - 1) % count
        };
        completion.scroll.scroll_to_item(completion.selected);
        cx.stop_propagation();
        cx.notify();
    }

    fn completion_field(&self, label: &'static str, cx: &Context<Self>) -> impl IntoElement {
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
                // macOS may unmark the input while confirming a composition,
                // before it forwards that same Enter as a GPUI input action.
                let marked = this.search_is_composing(window, cx);
                if this.completion_mut().consume_composition_enter(marked) {
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                this.refresh_search_completion(window, cx);
                if !this.completion().items.is_empty() {
                    if let Some(context) = this.completion().context.clone() {
                        this.choose_search_completion(
                            &context,
                            this.completion().selected,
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
                if this.completion().items.is_empty() {
                    cx.propagate();
                } else {
                    this.completion_mut().dismiss();
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(Input::new(self.query_input()).aria_label(label).small())
            .child(
                canvas(
                    move |bounds, _, cx| {
                        entity.update(cx, |this, cx| {
                            if this.completion().bounds != bounds {
                                this.completion_mut().bounds = bounds;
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

    fn search_popup(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let completion = self.completion();
        if completion.items.is_empty() || !self.completion_visible() {
            return None;
        }
        let expected = completion.context.as_ref()?;
        let mut list = div()
            .id("search-suggestions")
            .role(Role::ListBox)
            .aria_label(if self.completion_english() {
                "Search suggestions"
            } else {
                "搜索建议"
            })
            .v_flex()
            .w(completion.bounds.size.width)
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
                if !this.completion().bounds.contains(&event.position) {
                    this.completion_mut().dismiss();
                    cx.notify();
                }
            }));
        for (index, item) in completion.items.iter().enumerate() {
            let expected = expected.clone();
            let accessible_context = expected.clone();
            let hint = if item.context.is_empty() {
                if self.completion_english() {
                    item.hint.0
                } else {
                    item.hint.1
                }
                .to_owned()
            } else {
                item.context.clone()
            };
            list = list.child(
                div()
                    .id(("search-suggestion", index))
                    .role(Role::ListBoxOption)
                    .aria_label(item.label.clone())
                    .aria_description(hint.clone())
                    .aria_selected(completion.selected == index)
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
                    .on_click(cx.listener(move |this, event, window, cx| {
                        if !matches!(event, ClickEvent::Mouse(_)) {
                            this.choose_search_completion(&accessible_context, index, window, cx);
                        }
                    }))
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
                            .child(hint),
                    ),
            );
        }
        // Render outside the field's scrolling container.
        Some(
            anchored()
                .position(completion.bounds.bottom_left())
                .offset(point(px(0.), px(4.)))
                .snap_to_window_with_margin(px(8.))
                .child(list)
                .into_any_element(),
        )
    }
}

impl SearchCompletionView for Desktop {
    fn query_input(&self) -> &Entity<InputState> {
        &self.inputs["search"]
    }
    fn completion(&self) -> &CompletionState {
        &self.search_completion
    }
    fn source_and_completion(&mut self) -> (&Value, &mut CompletionState) {
        (&self.snapshot["state"], &mut self.search_completion)
    }
    fn completion_visible(&self) -> bool {
        self.page == WorkspacePage::Preview
            && self.panel.is_none()
            && self.menu.is_none()
            && self.visible[1]
    }
    fn completion_english(&self) -> bool {
        self.english
    }
}

#[cfg(test)]
mod tests {
    use super::{CompletionContext, CompletionState};
    use serde_json::json;

    #[test]
    fn composition_confirmation_preserves_the_next_explicit_enter() {
        let mut completion = CompletionState::default();
        completion.start_composition();
        // AppKit can unmark the text before dispatching the confirming Enter.
        assert!(completion.consume_composition_enter(false));
        assert!(!completion.consume_composition_enter(false));
        // Confirming a still-marked range is also handled before search actions.
        assert!(completion.consume_composition_enter(true));
    }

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
