use crate::controller::*;
use crate::formatting::*;
use crate::presentation::Repaint;
use crate::services::media::*;
use crate::services::playback::*;
use crate::view::FolderApp;
use crate::view::formatting::format_thumbnail_duration;
use eframe::egui;
use folder::idle_proxy::*;
use folder::media_identity::*;
use folder::preferences::*;
use folder::proxy::*;
use folder::tagging::*;
use folder::{MediaScanner, ScanOptions};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant, SystemTime};
use std::{env, thread};
fn repaint(context: &egui::Context) -> Repaint {
    let context = context.clone();
    Repaint::new(move |delay| context.request_repaint_after(delay))
}

mod idle_proxy_ui_tests;
mod label_tests;
mod project_tests;

mod thumbnail_duration_tests;

mod playback_tests;

mod controller_actions_tests;
mod presentation_tests;

mod source_tape_tests;
mod tag_merge_ui_tests;
