use eframe::egui::{self, Color32, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Vec2};

const MARKER: Color32 = Color32::from_rgb(218, 222, 228);
const PLAYHEAD: Color32 = Color32::from_rgb(235, 82, 82);

/// Retain the native slider's scrubbing and accessibility, with a compact
/// source-viewer range: opposing brackets, one selection bar, and a playhead.
pub fn video_timeline(
    ui: &mut Ui,
    seconds: &mut f64,
    duration: f64,
    in_point: Option<f64>,
    out_point: Option<f64>,
    buffered_ranges: &[(f64, f64)],
) -> Response {
    ui.scope(|ui| {
        let width = ui.available_width();
        ui.spacing_mut().slider_width = width;
        let (labels, _) = ui.allocate_exact_size(Vec2::new(width, 14.0), Sense::hover());
        let response = ui.add_enabled(
            duration.is_finite() && duration > 0.0,
            egui::Slider::new(seconds, 0.0..=duration.max(0.0))
                .show_value(false)
                .smart_aim(false)
                .handle_shape(egui::style::HandleShape::Circle),
        );
        // egui 0.29 maps values to circular-handle centers (radius height/2.5).
        let rail = response
            .rect
            .shrink2(Vec2::new(response.rect.height() / 2.5, 0.0));
        let position = |time: f64| -> Option<f32> {
            (duration.is_finite()
                && duration > 0.0
                && time.is_finite()
                && time >= 0.0
                && time <= duration)
                .then(|| rail.left() + rail.width() * (time / duration) as f32)
        };
        let painter = ui.painter();
        // Paint over the native slider while preserving its interaction response.
        painter.rect_filled(response.rect, 0.0, ui.visuals().panel_fill);
        let track = Rect::from_min_max(
            Pos2::new(rail.left(), rail.center().y - 4.0),
            Pos2::new(rail.right(), rail.center().y + 4.0),
        );
        painter.rect_filled(track, 1.0, Color32::from_gray(65));
        // Completed proxy ranges occupy the lower edge of the rail so they stay
        // visible alongside the neutral I/O selection band and red playhead.
        let buffered_track = Rect::from_min_max(
            Pos2::new(track.left(), track.bottom() + 3.0),
            Pos2::new(track.right(), track.bottom() + 5.0),
        );
        painter.rect_filled(buffered_track, 0.0, Color32::from_gray(45));
        for &(start, end) in buffered_ranges {
            if !start.is_finite() || !end.is_finite() || end <= start {
                continue;
            }
            if let (Some(left), Some(right)) = (
                position(start.clamp(0.0, duration.max(0.0))),
                position(end.clamp(0.0, duration.max(0.0))),
            )
                && left < right {
                    painter.rect_filled(
                        Rect::from_min_max(
                            Pos2::new(left, buffered_track.top()),
                            Pos2::new(right, buffered_track.bottom()),
                        ),
                        0.0,
                        Color32::from_rgb(102, 172, 191),
                    );
                }
        }
        if response.has_focus() {
            painter.rect_stroke(
                response.rect,
                2.0,
                Stroke::new(1.0_f32, Color32::from_gray(110)),
                egui::StrokeKind::Middle,
            );
        }
        let in_x = in_point.and_then(position);
        let out_x = out_point.and_then(position);
        if let (Some(left), Some(right)) = (in_x, out_x)
            && left < right {
                painter.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(left, track.top()),
                        Pos2::new(right, track.bottom()),
                    ),
                    0.0,
                    Color32::from_rgb(135, 144, 155),
                );
            }
        let close = in_x
            .zip(out_x)
            .is_some_and(|(left, right)| (right - left).abs() < 36.0);
        for (x, time, label, inward) in [(in_x, in_point, "I", 1.0), (out_x, out_point, "O", -1.0)]
        {
            if let (Some(x), Some(time)) = (x, time) {
                let top = track.top() - 2.0;
                let bottom = track.bottom() + 2.0;
                painter.line_segment(
                    [Pos2::new(x, top), Pos2::new(x, bottom)],
                    Stroke::new(2.0_f32, MARKER),
                );
                for y in [top, bottom] {
                    painter.line_segment(
                        [Pos2::new(x, y), Pos2::new(x + inward * 6.0, y)],
                        Stroke::new(2.0_f32, MARKER),
                    );
                }
                if !close {
                    painter.text(
                        Pos2::new(x, labels.center().y),
                        egui::Align2::CENTER_CENTER,
                        label,
                        FontId::monospace(11.0),
                        MARKER,
                    );
                }
                ui.interact(
                    Rect::from_center_size(Pos2::new(x, track.center().y), Vec2::new(14.0, 22.0)),
                    ui.id().with(("timeline-marker", label)),
                    Sense::hover(),
                )
                .on_hover_text(format!("{label}：{time:.3} 秒"));
            }
        }
        if close {
            let x = ((in_x.unwrap() + out_x.unwrap()) / 2.0).clamp(
                labels.left() + 18.0,
                labels.right().max(labels.left() + 36.0) - 18.0,
            );
            painter.text(
                Pos2::new(x, labels.center().y),
                egui::Align2::CENTER_CENTER,
                "I / O",
                FontId::monospace(11.0),
                MARKER,
            );
        }
        if let Some(x) = position(*seconds) {
            let top = track.top() - 5.0;
            painter.line_segment(
                [Pos2::new(x, top), Pos2::new(x, track.bottom() + 4.0)],
                Stroke::new(1.5_f32, PLAYHEAD),
            );
            painter.add(Shape::convex_polygon(
                vec![
                    Pos2::new(x - 4.0, top - 4.0),
                    Pos2::new(x + 4.0, top - 4.0),
                    Pos2::new(x, top),
                ],
                PLAYHEAD,
                Stroke::NONE,
            ));
        }
        response
            .on_hover_text("蓝色底线表示已完成的代理缓存；拖动时间轴预览；暂停时 ←/→ 逐帧预览 (24 fps)；Ctrl/⌘+I 标记入点，Ctrl/⌘+O 标记出点")
    })
    .inner
}
