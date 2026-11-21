use super::*;

impl FolderApp {
    pub(crate) fn handle_keyboard(&mut self, context: &egui::Context) {
        let timeline_focused = self
            .view
            .timeline_slider_id
            .is_some_and(|id| context.memory(|memory| memory.has_focus(id)));
        if self.controller.organization_running()
            || self.view.text_input_focused
            || self.view.preview_audio_focused
            || self.view.tools_open
            || (self.controller.model.media_tools_error.is_some() && !self.view.tools_dismissed)
            || egui::Popup::is_any_open(context)
            || self.controller.model.show_rules
            || self.controller.model.show_proxy_location
            || self.controller.model.show_organize_plan
        {
            return;
        }
        if self.controller.selected_media_is_video() {
            // Consume repeats too, so a focused button cannot activate a second
            // time while Space is held. Text fields and dialogs retain Space.
            let mut toggle = false;
            context.input_mut(|input| {
                input.events.retain(|event| {
                    if let egui::Event::Key {
                        key: egui::Key::Space,
                        pressed: true,
                        repeat,
                        modifiers,
                        ..
                    } = event
                        && modifiers.is_none()
                    {
                        toggle |= !repeat;
                        return false;
                    }
                    true
                });
            });
            if toggle {
                self.controller.toggle_selected_playback(&repaint(context));
                return;
            }
            // Override the slider's pixel-sized arrow increments with exact
            // preview frames. Consume arrows while playing too, so a focused
            // slider cannot accidentally seek and stop playback.
            let mut steps = Vec::new();
            context.input_mut(|input| {
                input.events.retain(|event| {
                    if let egui::Event::Key {
                        key: key @ (egui::Key::ArrowLeft | egui::Key::ArrowRight),
                        pressed: true,
                        modifiers,
                        ..
                    } = event
                        && modifiers.is_none()
                    {
                        steps.push(*key == egui::Key::ArrowRight);
                        return false;
                    }
                    true
                });
            });
            for forward in steps {
                self.controller.step_video_frame(forward, &repaint(context));
            }
        }
        if context.wants_keyboard_input() && !timeline_focused {
            return;
        }
        let shortcuts: Vec<String> = context.input(|input| {
            input
                .events
                .iter()
                .filter_map(|event| {
                    if let egui::Event::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } = event
                    {
                        shortcut_from_key(*key, *modifiers)
                    } else {
                        None
                    }
                })
                .collect()
        });
        let active_dimension = self.active_dimension();
        for shortcut in shortcuts {
            if timeline_focused && self.controller.apply_range_shortcut(&shortcut) {
                return;
            }
            if !folder::tagging::is_reserved_shortcut(&shortcut) {
                if self
                    .controller
                    .model
                    .tags
                    .shortcut_target_in(active_dimension, &shortcut)
                    .is_some()
                    && let Some(path) = self
                        .controller
                        .model
                        .selected
                        .and_then(|i| self.controller.model.items.get(i))
                        .map(|v| v.relative_path.clone())
                {
                    let ids = self.controller.model.tags.shortcut_targets(&shortcut);
                    if let Err(error) = self.controller.apply_tags(&path, &ids) {
                        self.controller.model.message = error;
                    }
                    return;
                }
                continue;
            }
            if self.controller.apply_shortcut(&shortcut) {
                return;
            }
        }
        if timeline_focused {
            return;
        }
        let (next, previous) = context.input(|input| {
            (
                input.key_pressed(egui::Key::ArrowDown)
                    || (input.key_pressed(egui::Key::Enter) && !input.modifiers.shift),
                input.key_pressed(egui::Key::ArrowUp)
                    || (input.key_pressed(egui::Key::Enter) && input.modifiers.shift),
            )
        });
        if !next && !previous {
            return;
        }
        self.controller.navigate_media(next, &repaint(context));
    }
}

fn shortcut_from_key(key: egui::Key, modifiers: egui::Modifiers) -> Option<String> {
    let name = key.name();
    if name.len() != 1
        || !name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    {
        return None;
    }
    let mut result = String::new();
    if modifiers.ctrl {
        result.push_str("Ctrl+");
    }
    if modifiers.alt {
        result.push_str("Alt+");
    }
    if modifiers.shift {
        result.push_str("Shift+");
    }
    if modifiers.mac_cmd {
        result.push_str("Cmd+");
    }
    result.push_str(name);
    Some(result)
}
