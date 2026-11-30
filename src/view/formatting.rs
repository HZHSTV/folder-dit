use eframe::egui;
#[cfg(feature = "native-gui")]
use std::path::PathBuf;
#[cfg(feature = "native-gui")]
pub(crate) fn configure_chinese_font(context: &egui::Context) {
    let candidates = [
        // macOS
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
        "/System/Library/Fonts/STHeiti Light.ttc",
        // Windows
        "C:\\Windows\\Fonts\\msyh.ttc",
        "C:\\Windows\\Fonts\\simsun.ttc",
        // Linux
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
    ];

    let Some(font_path) = candidates
        .iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
    else {
        eprintln!("未找到系统中文字体，中文可能显示为方框");
        return;
    };

    let Ok(font_bytes) = std::fs::read(&font_path) else {
        eprintln!("无法读取中文字体：{}", font_path.display());
        return;
    };

    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "cjk".to_owned(),
        egui::FontData::from_owned(font_bytes).into(),
    );
    fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .insert(0, "cjk".to_owned());
    fonts
        .families
        .entry(egui::FontFamily::Monospace)
        .or_default()
        .insert(0, "cjk".to_owned());
    context.set_fonts(fonts);
}
/// Keep the name and shortcut as separate atoms: egui truncates the name
/// against the space left by the shortcut and preserves the full hover text.
pub(super) fn tag_choice(
    ui: &mut egui::Ui,
    selected: bool,
    name: &str,
    shortcut: Option<&str>,
) -> egui::Response {
    let mut button = egui::Button::selectable(selected, name).truncate();
    let full = if let Some(key) = shortcut.filter(|key| !key.is_empty()) {
        let suffix = format!("({key})");
        button = button.right_text(suffix.clone());
        format!("{name} {suffix}")
    } else {
        name.to_owned()
    };
    let response = ui.add(button);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            &full,
        )
    });
    response.on_hover_text(full)
}

pub(crate) fn media_type_label(media_type: folder::MediaType) -> &'static str {
    media_type.label()
}
pub(crate) fn status_icon(status: folder::MediaStatus) -> &'static str {
    match status {
        folder::MediaStatus::Ready => "●",
        folder::MediaStatus::ZeroSize => "!",
        folder::MediaStatus::Unsupported => "?",
        folder::MediaStatus::MissingDate => "!",
    }
}
pub(crate) fn status_color(status: folder::MediaStatus) -> egui::Color32 {
    match status {
        folder::MediaStatus::Ready => egui::Color32::from_rgb(50, 160, 80),
        folder::MediaStatus::ZeroSize
        | folder::MediaStatus::Unsupported
        | folder::MediaStatus::MissingDate => egui::Color32::from_rgb(210, 60, 60),
    }
}
pub(crate) fn format_thumbnail_duration(seconds: Option<f64>) -> Option<String> {
    let seconds = seconds
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.0 && *seconds < u64::MAX as f64)?;
    let total_seconds = seconds.floor() as u64;
    let seconds = total_seconds % 60;
    let minutes = (total_seconds / 60) % 60;
    let hours = total_seconds / 3600;
    Some(if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    })
}
pub(crate) fn draw_thumbnail_duration(ui: &egui::Ui, thumbnail_rect: egui::Rect, duration: &str) {
    let painter = ui
        .painter()
        .with_clip_rect(thumbnail_rect.intersect(ui.clip_rect()));
    let galley = painter.layout_no_wrap(
        duration.to_string(),
        egui::FontId::monospace(11.0),
        egui::Color32::WHITE,
    );
    let padding = egui::vec2(4.0, 2.0);
    let badge_size = galley.size() + 2.0 * padding;
    let badge_rect = egui::Rect::from_min_size(
        thumbnail_rect.right_bottom() - egui::vec2(3.0, 3.0) - badge_size,
        badge_size,
    );
    painter.rect_filled(badge_rect, 2.0, egui::Color32::from_black_alpha(210));
    painter.galley(badge_rect.min + padding, galley, egui::Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_tag_label_leaves_its_shortcut_visible_inside_a_narrow_pane() {
        let name = "场景Scene".repeat(40);
        let context = egui::Context::default();
        let mut button = egui::Rect::NOTHING;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(156., 100.),
            )),
            ..Default::default()
        };
        let output = context.run(input, |cx| {
            egui::CentralPanel::default().show(cx, |ui| {
                button = tag_choice(ui, true, &name, Some("Ctrl+1")).rect;
            });
        });
        assert!(button.width() <= 141.0, "width = {}", button.width());
        let texts: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text),
                _ => None,
            })
            .collect();
        assert!(
            texts
                .iter()
                .any(|text| text.galley.text() == name && text.galley.elided)
        );
        let shortcut = texts
            .iter()
            .find(|text| text.galley.text() == "(Ctrl+1)")
            .unwrap();
        assert!(!shortcut.galley.elided);
        assert!(button.contains_rect(shortcut.visual_bounding_rect()));
    }
}
