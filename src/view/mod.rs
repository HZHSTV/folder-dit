//! Native desktop view: widgets, input routing, dialogs and GPU textures.
mod dialogs;
pub(crate) mod formatting;
mod keyboard;
mod media;
mod preview;
mod sidebar;
mod textures;
mod timeline;
mod toolbar;

use crate::controller::Controller;
use crate::formatting::{buffered_seconds, format_duration, human_size};
use crate::model::empty_rule;
use crate::presentation::Repaint;
use eframe::egui;
use folder::idle_proxy::IdleProxyStatus;
use folder::media_tree::MediaTree;
use folder::preferences::FileView;
use folder::proxy::ProxySize;
use folder::tagging::{TagTree, validate_shortcut};
use formatting::*;
use std::path::PathBuf;
use std::sync::atomic::Ordering;

pub(crate) struct FolderApp {
    pub(crate) controller: Controller,
    pub(crate) view: ViewState,
}
impl Default for FolderApp {
    fn default() -> Self {
        Self {
            controller: Controller::clip_only(),
            view: ViewState::default(),
        }
    }
}
#[derive(Default)]
pub(crate) struct ViewState {
    pub(crate) active_dimension: Option<TagTree>,
    pub(crate) dimension_name: String,
    pub(crate) dimension_edit: Option<DimensionEdit>,
    pub(crate) tools_open: bool,
    pub(crate) tools_dismissed: bool,
    pub(crate) text_input_focused: bool,
    preview_audio_focused: bool,
    pending_volume: Option<(u8, std::time::Instant)>,
    pub(crate) timeline_slider_id: Option<egui::Id>,
    pub(crate) preview_texture: Option<egui::TextureHandle>,
    pub(crate) playback_texture: Option<egui::TextureHandle>,
    pub(crate) thumbnails: std::collections::HashMap<PathBuf, egui::TextureHandle>,
    pub(crate) tag_merge_confirmation: Option<TagMergeConfirmation>,
}
pub(crate) struct DimensionEdit {
    pub(crate) generation: u64,
    pub(crate) revision: String,
    pub(crate) dimension: folder::tagging::TagDimension,
}
pub(crate) struct TagMergeConfirmation {
    generation: u64,
    revision: String,
    duplicate_count: usize,
}
fn repaint(context: &egui::Context) -> Repaint {
    let context = context.clone();
    Repaint::new(move |delay| context.request_repaint_after(delay))
}
impl FolderApp {
    fn active_dimension(&mut self) -> TagTree {
        let dimensions = &self.controller.model.tags.dimensions;
        let active = self
            .view
            .active_dimension
            .filter(|id| dimensions.iter().any(|dimension| dimension.id == *id))
            .or_else(|| dimensions.first().map(|dimension| dimension.id))
            .unwrap_or(TagTree::Category);
        self.view.active_dimension = Some(active);
        active
    }

    #[cfg(feature = "native-gui")]
    fn new(creation_context: &eframe::CreationContext<'_>) -> Self {
        configure_chinese_font(&creation_context.egui_ctx);
        let mut app = Self::default();
        app.controller
            .load_appearance(folder::appearance::default_path());
        let _ = app
            .controller
            .check_media_tools(None, false, &repaint(&creation_context.egui_ctx));
        app
    }
}

#[cfg(feature = "native-gui")]
pub(crate) fn run_gui() -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Folder DIT")
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([860.0, 560.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Folder DIT",
        options,
        Box::new(|creation_context| Ok(Box::new(FolderApp::new(creation_context)))),
    )
    .map_err(|error| error.to_string())
}

impl eframe::App for FolderApp {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        if self
            .view
            .pending_volume
            .is_some_and(|(_, due)| std::time::Instant::now() >= due)
        {
            self.commit_preview_volume();
        }
        self.controller.poll_workers(&repaint(context));
        self.handle_keyboard(context);
        self.controller.poll_playback(&repaint(context));
        self.controller.update_preview(&repaint(context));

        self.sync_textures(context);

        self.render_toolbar(context);
        self.render_status(context);
        self.render_sidebar(context);
        // Earlier panels can switch projects or remove media. Reflect those
        // model changes before choosing the texture for this frame's preview.
        self.sync_textures(context);
        self.render_preview(context);
        if !self.controller.organization_running() {
            self.show_tag_rules(context);
            self.show_organize_plan(context);
            self.proxy_location_dialog(context);
            self.media_tools_dialog(context);
        }
        self.controller.update_selected_proxy(&repaint(context));
        self.controller.update_idle_proxy(&repaint(context));
    }
}
