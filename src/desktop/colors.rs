//! Shared browser/native colors, audited by desktop/tests/contrast.test.ts.
use super::*;
use std::sync::OnceLock;

pub(super) fn color(name: &str, dark: bool) -> Hsla {
    static PALETTES: OnceLock<HashMap<String, HashMap<String, String>>> = OnceLock::new();
    let palettes = PALETTES.get_or_init(|| {
        serde_json::from_str(include_str!("../../desktop/shared/colors.json"))
            .expect("bundled UI palette must be valid JSON")
    });
    let hex = &palettes[if dark { "dark" } else { "light" }][name];
    assert_eq!(hex.len(), 7, "native colors must be opaque RGB");
    rgb(u32::from_str_radix(&hex[1..], 16).expect("bundled UI color must be hexadecimal")).into()
}

pub(super) fn ui_color(name: &str, cx: &App) -> Hsla {
    color(name, cx.theme().mode == ThemeMode::Dark)
}

/// Selected choices retain a checkmark as well as a contrasting fill.
pub(super) trait ChoiceButton {
    fn choice(self, selected: bool) -> Self;
}

impl ChoiceButton for Button {
    fn choice(self, selected: bool) -> Self {
        self.selected(selected)
            .toggled(selected)
            .when(selected, |button| button.primary().icon(IconName::Check))
    }
}
