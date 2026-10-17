use eframe::egui;
use egui::{Color32, FontId, Stroke, Vec2};

pub(super) const CANVAS: Color32 = Color32::from_rgb(23, 25, 29);

#[derive(Default)]
pub struct UiState {
    pub reduced_motion: bool,
}

pub fn configure(context: &egui::Context) {
    context.set_theme(egui::ThemePreference::System);
    context.all_styles_mut(|style| {
        style.text_styles = [
            (egui::TextStyle::Heading, FontId::proportional(20.0)),
            (egui::TextStyle::Body, FontId::proportional(14.0)),
            (egui::TextStyle::Button, FontId::proportional(13.0)),
            (egui::TextStyle::Small, FontId::proportional(11.0)),
            (egui::TextStyle::Monospace, FontId::monospace(12.0)),
        ]
        .into();
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(10.0, 6.0);
        style.spacing.interact_size.y = 28.0;
        style.spacing.indent = 14.0;
        style.animation_time = 0.12;
        let dark = style.visuals.dark_mode;
        let visuals = &mut style.visuals;
        let text = if dark {
            Color32::from_rgb(228, 231, 237)
        } else {
            Color32::from_rgb(29, 29, 31)
        };
        visuals.widgets.noninteractive.fg_stroke.color = text;
        visuals.widgets.inactive.fg_stroke.color = text;
        visuals.panel_fill = if dark {
            Color32::from_rgb(39, 39, 41)
        } else {
            Color32::from_rgb(245, 245, 247)
        };
        visuals.window_fill = if dark {
            Color32::from_rgb(42, 44, 49)
        } else {
            Color32::WHITE
        };
        visuals.extreme_bg_color = if dark {
            Color32::from_rgb(27, 29, 33)
        } else {
            Color32::from_rgb(237, 239, 243)
        };
        visuals.faint_bg_color = if dark {
            Color32::from_rgb(47, 49, 55)
        } else {
            Color32::from_rgb(234, 237, 242)
        };
        visuals.selection.bg_fill = if dark {
            Color32::from_rgb(37, 75, 116)
        } else {
            Color32::from_rgb(214, 232, 252)
        };
        visuals.selection.stroke = Stroke::new(
            2.0,
            if dark {
                Color32::from_rgb(41, 151, 255)
            } else {
                Color32::from_rgb(0, 113, 227)
            },
        );
        visuals.widgets.inactive.weak_bg_fill = if dark {
            Color32::from_rgb(54, 57, 63)
        } else {
            Color32::from_rgb(231, 234, 239)
        };
        visuals.widgets.hovered.weak_bg_fill = if dark {
            Color32::from_rgb(66, 71, 80)
        } else {
            Color32::from_rgb(220, 227, 237)
        };
        visuals.widgets.active.weak_bg_fill = visuals.selection.bg_fill;
        for widget in [
            &mut visuals.widgets.inactive,
            &mut visuals.widgets.hovered,
            &mut visuals.widgets.active,
        ] {
            widget.rounding = egui::Rounding::same(8.0);
        }
        visuals.window_rounding = egui::Rounding::same(10.0);
        visuals.menu_rounding = egui::Rounding::same(8.0);
    });
}

pub fn error_color(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(255, 153, 153)
    } else {
        Color32::from_rgb(174, 45, 52)
    }
}

pub fn secondary_color(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(176, 183, 197)
    } else {
        Color32::from_rgb(94, 103, 118)
    }
}

/// Keep native button semantics and a stationary hit target; animate only paint.
pub struct PressButton<'a>(egui::Button<'a>);

impl<'a> PressButton<'a> {
    pub fn new(text: impl Into<egui::WidgetText>) -> Self {
        Self(egui::Button::new(text))
    }

    pub fn small(self) -> Self {
        Self(self.0.small())
    }
    pub fn frame(self, frame: bool) -> Self {
        Self(self.0.frame(frame))
    }
    pub fn truncate(self) -> Self {
        Self(self.0.truncate())
    }
}

#[derive(Clone, Copy)]
struct PressSpring {
    scale: f32,
    velocity: f32,
}

impl egui::Widget for PressButton<'_> {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        let painter = ui.painter().clone();
        let start = painter.add(egui::Shape::Noop);
        let response = ui.add(self.0);
        let end = painter.add(egui::Shape::Noop);
        let id = response.id.with("press-spring");
        if ui.style().animation_time == 0.0 {
            ui.ctx().data_mut(|data| data.remove::<PressSpring>(id));
            return response;
        }
        let target = if response.is_pointer_button_down_on() && ui.is_enabled() {
            0.97
        } else {
            1.0
        };
        let mut spring = ui
            .ctx()
            .data_mut(|data| data.get_temp::<PressSpring>(id))
            .unwrap_or(PressSpring {
                scale: 1.0,
                velocity: 0.0,
            });
        let dt = ui.input(|input| input.stable_dt).clamp(0.0, 0.05);
        // Analytic critically damped spring, retaining velocity when retargeted.
        let omega = 34.0;
        let displacement = spring.scale - target;
        let c = spring.velocity + omega * displacement;
        let decay = (-omega * dt).exp();
        spring.scale = target + (displacement + c * dt) * decay;
        spring.velocity = (spring.velocity - omega * c * dt) * decay;
        if (spring.scale - target).abs() > 0.0001 || spring.velocity.abs() > 0.001 {
            ui.ctx().request_repaint();
        } else {
            spring.scale = target;
            spring.velocity = 0.0;
        }
        ui.ctx().data_mut(|data| data.insert_temp(id, spring));
        let transform = egui::emath::TSTransform {
            scaling: spring.scale,
            translation: response.rect.center().to_vec2() * (1.0 - spring.scale),
        };
        ui.ctx().graphics_mut(|graphics| {
            graphics
                .entry(painter.layer_id())
                .transform_range(start, end, transform);
        });
        response
    }
}

pub fn button(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) -> egui::Response {
    ui.add(PressButton::new(text))
}

pub fn small_button(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) -> egui::Response {
    ui.add(PressButton::new(text).small())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(
        context: &egui::Context,
        time: f64,
        events: Vec<egui::Event>,
        enabled: bool,
    ) -> egui::Response {
        let mut response = None;
        let _ = context.run(
            egui::RawInput {
                time: Some(time),
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(400.0, 200.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    response = Some(ui.add_enabled(enabled, PressButton::new("Test button")));
                });
            },
        );
        response.unwrap()
    }

    fn pointer(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    #[test]
    fn press_animates_without_moving_hit_target_and_release_outside_cancels() {
        let context = egui::Context::default();
        configure(&context);
        let first = frame(&context, 0.0, vec![], true);
        let pressed = frame(&context, 0.02, pointer(first.rect.center(), true), true);
        assert_eq!(first.rect, pressed.rect);
        assert!(!pressed.clicked());
        let spring = context
            .data_mut(|data| data.get_temp::<PressSpring>(pressed.id.with("press-spring")))
            .unwrap();
        assert!(spring.scale < 1.0 && spring.scale >= 0.97);
        let released = frame(
            &context,
            0.04,
            pointer(egui::pos2(350.0, 150.0), false),
            true,
        );
        assert!(!released.clicked());
        let settled = frame(&context, 1.0, vec![], true);
        assert_eq!(settled.rect, first.rect);
    }

    #[test]
    fn click_commits_on_release_and_reduce_motion_preserves_semantics() {
        let context = egui::Context::default();
        configure(&context);
        context.all_styles_mut(|style| style.animation_time = 0.0);
        let first = frame(&context, 0.0, vec![], true);
        let pressed = frame(&context, 0.02, pointer(first.rect.center(), true), true);
        assert!(!pressed.clicked());
        assert!(
            context
                .data_mut(|data| data.get_temp::<PressSpring>(pressed.id.with("press-spring")))
                .is_none()
        );
        assert!(frame(&context, 0.04, pointer(first.rect.center(), false), true).clicked());
        assert!(!frame(&context, 0.06, vec![], true).clicked());
        let _ = frame(&context, 0.08, pointer(first.rect.center(), true), false);
        assert!(!frame(&context, 0.10, pointer(first.rect.center(), false), false).clicked());
    }
}
