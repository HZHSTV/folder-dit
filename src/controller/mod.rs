//! Application orchestration. No egui widgets, textures, or native file dialogs.
mod actions;
mod appearance;
mod filters;
mod media_tools;
mod navigation;
mod organization;
mod preset;
mod preview;
mod probes;
mod project;
mod proxy;
mod source_tape;
mod tagging;
mod thumbnails;
#[cfg(any(
    feature = "video-map-prototype",
    all(
        feature = "gpui-desktop",
        any(target_os = "macos", target_os = "windows")
    )
))]
pub(crate) mod video_map;

use crate::model::*;
use crate::presentation::Repaint;
use crate::services::media::{DecodedImage, load_preview_image};
use crate::services::playback::*;
use folder::idle_proxy::{IdleProxyStatus, IdleProxyWorker};
use folder::media_identity::{
    ScannedMediaIdentity, reconcile_media_identities, scan_media_identities,
};
use folder::preferences::{FileView, ProjectConfig};
use folder::proxy::{ProxyCache, ProxySize};
use folder::tagging::{TagStore, TagTree};
use folder::{AppConfig, MediaScanner, ProjectRegistry, ScanOptions};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

pub(crate) struct Controller {
    source_tape_supported: bool,
    pub(crate) model: AppModel,
    pub(crate) export_job: Option<VideoExportJob>,
    pub(crate) tools_job: Option<VideoExportJob>,
    organization_job: Option<organization::OrganizationJob>,
    pub(crate) playback: Option<PlaybackState>,
    pub(crate) preview_control: Option<Arc<PlaybackControl>>,
    pub(crate) proxy_cache: Option<Arc<ProxyCache>>,
    pub(crate) idle_proxy: Option<IdleProxyWorker>,
    pub(crate) idle_proxy_scope: Option<IdleProxyScope>,
    pub(crate) selected_proxy: Option<IdleProxyWorker>,
    pub(crate) selected_proxy_scope: Option<SelectedProxyScope>,
    pub(crate) buffered_cache: Option<Arc<ProxyCache>>,
    pub(crate) buffered_generation: u64,
    pub(crate) buffered_revision: Option<u64>,
    pub(crate) buffered_request: Option<(u64, u64)>,
    pub(crate) worker_sender: Sender<WorkerResult>,
    pub(crate) worker_receiver: Receiver<WorkerResult>,
    pub(crate) pending_probes: HashMap<PathBuf, u64>,
    pub(crate) pending_thumbnails: HashSet<PathBuf>,
    pub(crate) failed_thumbnails: HashSet<PathBuf>,
    thumbnail_work: thumbnails::ThumbnailWork,
    pub(crate) preview_request: Option<(PathBuf, u64)>,
    pub(crate) preview_generation: u64,
    pub(crate) preview_change_at: Option<Instant>,
    pub(crate) selected_at: Option<Instant>,
}
impl Default for Controller {
    fn default() -> Self {
        let (worker_sender, worker_receiver) = mpsc::channel();
        Self {
            source_tape_supported: true,
            model: AppModel::default(),
            export_job: None,
            tools_job: None,
            organization_job: None,
            playback: None,
            preview_control: None,
            proxy_cache: None,
            idle_proxy: None,
            idle_proxy_scope: None,
            selected_proxy: None,
            selected_proxy_scope: None,
            buffered_cache: None,
            buffered_generation: 0,
            buffered_revision: None,
            buffered_request: None,
            worker_sender,
            worker_receiver,
            pending_probes: HashMap::new(),
            pending_thumbnails: HashSet::new(),
            failed_thumbnails: HashSet::new(),
            thumbnail_work: thumbnails::ThumbnailWork::default(),
            preview_request: None,
            preview_generation: 0,
            preview_change_at: None,
            selected_at: None,
        }
    }
}

impl Controller {
    /// The legacy native timeline only represents the current source. Keep its
    /// runtime behavior local without changing the project's saved browser mode.
    #[cfg(feature = "native-gui")]
    pub(crate) fn clip_only() -> Self {
        let mut controller = Self::default();
        controller.source_tape_supported = false;
        controller
    }
}

pub(crate) struct IdleProxyScope {
    pub(crate) root: PathBuf,
    pub(crate) scan_generation: u64,
    pub(crate) cache: Arc<ProxyCache>,
    pub(crate) size: ProxySize,
    pub(crate) sources: Vec<ProxySource>,
}

pub(crate) struct SelectedProxyScope {
    pub(crate) root: Option<PathBuf>,
    pub(crate) scan_generation: u64,
    pub(crate) source: BufferedProxySource,
    pub(crate) cache: Arc<ProxyCache>,
    #[cfg(feature = "native-gui")]
    pub(crate) start_chunk: u64,
}

pub(crate) enum WorkerResult {
    MediaTools {
        refresh: bool,
        invalid_config: bool,
        result: Result<(), String>,
        package_manager: Option<&'static str>,
        windows_build: Option<u32>,
        install_log: Option<String>,
    },
    Scan(
        u64,
        PathBuf,
        Result<(folder::ScanReport, Vec<ScannedMediaIdentity>), String>,
    ),
    Probe(
        u64,
        PathBuf,
        Result<folder::MediaMetadata, folder::ProbeError>,
    ),
    ImageValidation(u64, PathBuf, Result<(u32, u32), String>),
    Preview(
        u64,
        PathBuf,
        u64,
        Result<(DecodedImage, Option<f64>), String>,
    ),
    ProxyRanges(
        u64,
        BufferedProxySource,
        u64,
        Result<Vec<(f64, f64)>, String>,
    ),
    VideoExport(PathBuf, Result<(), String>),
    OrganizationReady,
}

pub(crate) struct VideoExportJob {
    pub(crate) cancel: Arc<AtomicBool>,
    pub(crate) worker: thread::JoinHandle<()>,
}

impl Drop for Controller {
    fn drop(&mut self) {
        self.cancel_organization();
        self.cancel_thumbnails();
        if let Some(job) = self.tools_job.take() {
            job.cancel.store(true, Ordering::Relaxed);
            let _ = job.worker.join();
        }
        self.stop_idle_proxy();
        self.stop_playback();
        if let Some(job) = self.export_job.take() {
            job.cancel.store(true, Ordering::Relaxed);
            let _ = job.worker.join();
        }
        self.drain_thumbnails();
        self.finish_organization_on_drop();
        if let Some(path) = &self.model.tag_path
            && let Err(error) = self.model.tags.save_project(path)
        {
            eprintln!("退出前保存项目数据库失败：{error}");
        }
    }
}
