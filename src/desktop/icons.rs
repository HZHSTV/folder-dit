//! Embedded desktop symbols with no system-font or network dependency.
use gpui::{AssetSource, SharedString};
use gpui_component::IconNamed;
use std::borrow::Cow;

#[derive(Clone, Copy)]
pub(super) enum TransportIcon {
    PreviousFrame,
    Slower,
    Play,
    Pause,
    Faster,
    NextFrame,
}

const ICONS: [(&str, &[u8]); 6] = [
    ("transport/previous-frame.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M4 4h2v16H4zM19 4v16L8 12z"/></svg>"#),
    ("transport/slower.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 5v14L2 12zM22 5v14l-10-7z"/></svg>"#),
    ("transport/play.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M6 3v18l16-9z"/></svg>"#),
    ("transport/pause.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M5 3h5v18H5zM14 3h5v18h-5z"/></svg>"#),
    ("transport/faster.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M2 5v14l10-7zM12 5v14l10-7z"/></svg>"#),
    ("transport/next-frame.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M18 4h2v16h-2zM5 4v16l11-8z"/></svg>"#),
];

impl IconNamed for TransportIcon {
    fn path(self) -> SharedString {
        ICONS[self as usize].0.into()
    }
}

// The catalog has more named icons than the default GPUI component bundle.
gpui_component_assets::icon_assets!(DesktopIcons, [VolumeX, Volume2, CirclePlay, Tags]);

pub(super) struct DesktopAssets;
impl AssetSource for DesktopAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = ICONS.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        if let Some(bytes) = DesktopIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_component_assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        let mut entries = gpui_component_assets::Assets.list(path)?;
        entries.extend(DesktopIcons.list(path)?);
        entries.extend(
            ICONS
                .iter()
                .filter(|(name, _)| name.starts_with(path))
                .map(|(name, _)| (*name).into()),
        );
        Ok(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_component_assets::IconName;

    #[test]
    fn guide_setup_and_audio_symbols_are_bundled() {
        let listed = DesktopAssets.list("icons/").unwrap();
        for name in [
            IconName::VolumeX,
            IconName::Volume2,
            IconName::FolderOpen,
            IconName::CirclePlay,
            IconName::Tags,
            IconName::LoaderCircle,
            IconName::CircleCheck,
            IconName::TriangleAlert,
            IconName::ExternalLink,
        ] {
            let path = name.path();
            assert!(listed.contains(&path), "{path}");
            let svg = DesktopAssets.load(&path).unwrap().unwrap();
            assert!(svg.windows(4).any(|part| part == b"<svg"), "{path}");
        }
    }
}
