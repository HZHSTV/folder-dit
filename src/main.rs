#[cfg(test)]
mod label_tests;
#[cfg(test)]
mod project_tests;
mod timeline;
mod ui;

use eframe::egui;
use folder::idle_proxy::{IdleProxyStatus, IdleProxyWorker};
use folder::media_identity::{
    ScannedMediaIdentity, reconcile_media_identities, scan_media_identities,
};
use folder::media_tree::MediaTree;
use folder::preferences::{FileView, ProjectConfig};
use folder::proxy::{CHUNK_FRAMES, PROXY_FPS, ProxyCache, ProxyChunk, ProxySize};
use folder::tagging::{TagRule, TagStore, TagTree, validate_shortcut};
use folder::{AppConfig, MediaScanner, ProjectRegistry, ScanOptions};
use std::collections::HashSet;
use std::env;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use ui::{CANVAS, PressButton, button, error_color, small_button};

fn print_usage() {
    println!(
        "Folder DIT 基础核心\n\n用法:\n  folder init <项目目录>   注册项目并扫描素材\n  folder scan <项目目录>   重新扫描并输出素材列表\n  folder projects            显示已注册项目\n  folder help                显示帮助\n"
    );
}

fn main() {
    if env::args().len() == 1 {
        if let Err(error) = run_gui() {
            eprintln!("启动 GUI 失败：{error}");
            std::process::exit(1);
        }
        return;
    }

    let mut args = env::args().skip(1);
    let command = args.next().unwrap_or_else(|| "help".to_string());

    let result = match command.as_str() {
        "init" => args
            .next()
            .map(PathBuf::from)
            .ok_or_else(|| "缺少项目目录".to_string())
            .and_then(init_project),
        "scan" => args
            .next()
            .map(PathBuf::from)
            .ok_or_else(|| "缺少项目目录".to_string())
            .and_then(scan_project),
        "projects" => list_projects(),
        "help" | "--help" | "-h" => {
            print_usage();
            Ok(())
        }
        unknown => Err(format!("未知命令：{unknown}")),
    };

    if let Err(error) = result {
        eprintln!("错误：{error}");
        eprintln!();
        print_usage();
        std::process::exit(1);
    }
}

fn run_gui() -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Folder DIT")
            .with_inner_size([1180.0, 760.0])
            .with_icon(application_icon())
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

struct FolderApp {
    ui_state: ui::UiState,
    project_input: String,
    project_root: Option<PathBuf>,
    items: Vec<folder::MediaItem>,
    selected: Option<usize>,
    message: String,
    query: String,
    tag_query: String,
    date_from_query: String,
    date_to_query: String,
    preview_path: Option<PathBuf>,
    preview_texture: Option<egui::TextureHandle>,
    preview_error: Option<String>,
    preview_seconds: f64,
    split_in: Option<f64>,
    split_out: Option<f64>,
    split_source: Option<PathBuf>,
    export_job: Option<VideoExportJob>,
    loaded_preview_seconds: Option<f64>,
    playback: Option<PlaybackState>,
    preview_control: Option<Arc<PlaybackControl>>,
    preview_proxy_size: Option<ProxySize>,
    preferences: ProjectConfig,
    autoplay_pending: bool,
    proxy_cache: Option<Arc<ProxyCache>>,
    idle_proxy: Option<IdleProxyWorker>,
    idle_proxy_scope: Option<IdleProxyScope>,
    selected_proxy: Option<IdleProxyWorker>,
    selected_proxy_scope: Option<SelectedProxyScope>,
    buffered_ranges: Vec<(f64, f64)>,
    buffered_source: Option<BufferedProxySource>,
    buffered_cache: Option<Arc<ProxyCache>>,
    buffered_generation: u64,
    buffered_revision: Option<u64>,
    buffered_request: Option<(u64, u64)>,
    buffered_error: Option<String>,
    show_proxy_location: bool,
    config_error: Option<String>,
    playback_texture: Option<egui::TextureHandle>,
    is_playing: bool,
    worker_sender: Sender<WorkerResult>,
    worker_receiver: Receiver<WorkerResult>,
    pending_probes: HashSet<PathBuf>,
    thumbnails: std::collections::HashMap<PathBuf, egui::TextureHandle>,
    pending_thumbnails: HashSet<PathBuf>,
    failed_thumbnails: HashSet<PathBuf>,
    preview_request: Option<(PathBuf, u64)>,
    preview_generation: u64,
    preview_change_at: Option<Instant>,
    selected_at: Option<Instant>,
    preview_available_width: f32,
    text_input_focused: bool,
    timeline_slider_id: Option<egui::Id>,
    scroll_to_selected: bool,
    scanning: bool,
    scan_generation: u64,
    tags: TagStore,
    tag_path: Option<PathBuf>,
    tag_load_error: Option<String>,
    show_rules: bool,
    show_organize_plan: bool,
    organize_plan: Vec<OrganizeMove>,
    draft_rule: TagRule,
    manual_date_input: String,
}

#[derive(Clone)]
struct OrganizeMove {
    source: PathBuf,
    destination: PathBuf,
    state: Result<(), String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ProxySource {
    path: PathBuf,
    bytes: u64,
    modified: Option<SystemTime>,
}

impl From<&folder::MediaItem> for ProxySource {
    fn from(item: &folder::MediaItem) -> Self {
        Self {
            path: item.absolute_path.clone(),
            bytes: item.size,
            modified: item.modified,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct BufferedProxySource {
    source: ProxySource,
    size: ProxySize,
}

struct IdleProxyScope {
    root: PathBuf,
    scan_generation: u64,
    cache: Arc<ProxyCache>,
    size: ProxySize,
    sources: Vec<ProxySource>,
}

struct SelectedProxyScope {
    root: Option<PathBuf>,
    scan_generation: u64,
    source: BufferedProxySource,
    cache: Arc<ProxyCache>,
    start_chunk: u64,
}

enum WorkerResult {
    Scan(
        u64,
        PathBuf,
        Result<(folder::ScanReport, Vec<ScannedMediaIdentity>), String>,
    ),
    Probe(PathBuf, Result<folder::MediaMetadata, folder::ProbeError>),
    ImageValidation(PathBuf, Result<(), String>),
    Preview(
        u64,
        PathBuf,
        u64,
        Result<(egui::ColorImage, Option<f64>), String>,
    ),
    ProxyRanges(
        u64,
        BufferedProxySource,
        u64,
        Result<Vec<(f64, f64)>, String>,
    ),
    Thumbnail(PathBuf, Result<egui::ColorImage, String>),
    VideoExport(PathBuf, Result<(), String>),
}

struct VideoExportJob {
    cancel: Arc<AtomicBool>,
    worker: thread::JoinHandle<()>,
}

struct PlaybackState {
    control: Arc<PlaybackControl>,
    receiver: Receiver<PlaybackEvent>,
}

#[derive(Default)]
struct PlaybackControl {
    stop: AtomicBool,
    paused: Mutex<bool>,
    wake: Condvar,
    process: Mutex<Option<std::process::Child>>,
    encoder: Mutex<Option<std::process::Child>>,
    audio: Mutex<Option<std::process::Child>>,
}

impl PlaybackControl {
    fn pause(&self) {
        if let Ok(mut paused) = self.paused.lock() {
            *paused = true;
        }
        self.wake.notify_all();
        self.stop_audio();
    }

    fn resume(&self) {
        if let Ok(mut paused) = self.paused.lock() {
            *paused = false;
        }
        self.wake.notify_all();
    }

    fn stop(&self) {
        {
            // Use the same mutex as both paused waits so stop cannot notify in
            // between their predicate check and registration on the condvar.
            // Poisoning must not prevent cancellation or child cleanup.
            let _paused = self
                .paused
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            self.stop.store(true, Ordering::Relaxed);
            self.wake.notify_all();
        }
        for slot in [&self.process, &self.encoder] {
            // The stop flag is durable; workers observe it before spawning and
            // while supervising a child. Never block the GUI on their slots.
            if let Ok(mut process) = slot.try_lock() {
                if let Some(child) = process.as_mut() {
                    let _ = child.kill();
                }
            }
        }
        self.stop_audio();
    }

    fn wait_until_playing(&self) -> bool {
        let Ok(mut paused) = self.paused.lock() else {
            return false;
        };
        while *paused && !self.stop.load(Ordering::Relaxed) {
            let Ok(guard) = self.wake.wait(paused) else {
                return false;
            };
            paused = guard;
        }
        !self.stop.load(Ordering::Relaxed)
    }

    fn stop_audio(&self) {
        if let Ok(mut audio) = self.audio.lock() {
            if let Some(mut child) = audio.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

struct PlaybackFrame {
    rgba: Vec<u8>,
    seconds: f64,
    size: ProxySize,
}

enum PlaybackEvent {
    Frame(PlaybackFrame),
    Error(String),
    Warning(String),
}

impl Default for FolderApp {
    fn default() -> Self {
        let (worker_sender, worker_receiver) = mpsc::channel();
        Self {
            ui_state: ui::UiState::default(),
            project_input: String::new(),
            project_root: None,
            items: Vec::new(),
            selected: None,
            message: "请选择一个项目文件夹开始".to_string(),
            query: String::new(),
            tag_query: String::new(),
            date_from_query: String::new(),
            date_to_query: String::new(),
            preview_path: None,
            preview_texture: None,
            preview_error: None,
            preview_seconds: 0.0,
            split_in: None,
            split_out: None,
            split_source: None,
            export_job: None,
            loaded_preview_seconds: None,
            playback: None,
            preview_control: None,
            preview_proxy_size: None,
            preferences: ProjectConfig::default(),
            autoplay_pending: false,
            proxy_cache: None,
            idle_proxy: None,
            idle_proxy_scope: None,
            selected_proxy: None,
            selected_proxy_scope: None,
            buffered_ranges: Vec::new(),
            buffered_source: None,
            buffered_cache: None,
            buffered_generation: 0,
            buffered_revision: None,
            buffered_request: None,
            buffered_error: None,
            show_proxy_location: false,
            config_error: None,
            playback_texture: None,
            is_playing: false,
            worker_sender,
            worker_receiver,
            pending_probes: HashSet::new(),
            thumbnails: std::collections::HashMap::new(),
            pending_thumbnails: HashSet::new(),
            failed_thumbnails: HashSet::new(),
            preview_request: None,
            preview_generation: 0,
            preview_change_at: None,
            selected_at: None,
            preview_available_width: 800.0,
            text_input_focused: false,
            timeline_slider_id: None,
            scroll_to_selected: false,
            scanning: false,
            scan_generation: 0,
            tags: TagStore::default(),
            tag_path: None,
            tag_load_error: None,
            show_rules: false,
            show_organize_plan: false,
            organize_plan: Vec::new(),
            draft_rule: empty_rule(TagTree::Category, None),
            manual_date_input: String::new(),
        }
    }
}

impl FolderApp {
    fn stop_selected_proxy(&mut self) {
        if let Some(worker) = self.selected_proxy.take() {
            worker.stop();
        }
        self.selected_proxy_scope = None;
    }

    fn selected_proxy_pending(&self) -> bool {
        self.selected_proxy.as_ref().is_some_and(|worker| {
            matches!(
                worker.status(),
                IdleProxyStatus::Waiting
                    | IdleProxyStatus::Preparing { .. }
                    | IdleProxyStatus::CacheFull
            )
        })
    }

    fn playback_encoder_busy(&self) -> bool {
        self.playback.as_ref().is_some_and(|playback| {
            playback
                .control
                .encoder
                .try_lock()
                .map_or(true, |slot| slot.is_some())
        })
    }

    fn update_selected_proxy(&mut self, context: &egui::Context) {
        let scope = self.selected_proxy_source().zip(self.proxy_cache.clone());
        let Some((source, cache)) = scope.filter(|(source, _)| {
            !self.scanning
                && !self.show_proxy_location
                && self.config_error.is_none()
                && self.preview_change_at.is_none()
                && self.preview_path.as_ref() == Some(&source.source.path)
                && self.preview_proxy_size == Some(source.size)
                && (self.preview_request.is_some()
                    || self.playback.is_some()
                    || self.loaded_preview_seconds.is_some())
        }) else {
            self.stop_selected_proxy();
            return;
        };
        let scope_matches = self.selected_proxy_scope.as_ref().is_some_and(|scope| {
            scope.root == self.project_root
                && scope.scan_generation == self.scan_generation
                && scope.source == source
                && Arc::ptr_eq(&scope.cache, &cache)
        });
        if !scope_matches {
            self.stop_selected_proxy();
            let Ok((start_chunk, _)) = seek_frame(self.preview_seconds) else {
                return;
            };
            // Revoke the project worker before releasing selected-video work.
            // This path runs once per selection/seek/size, not per playhead frame.
            self.pause_idle_proxy();
            self.selected_proxy = Some(IdleProxyWorker::start_selected(
                source.source.path.clone(),
                start_chunk,
                Arc::clone(&cache),
                source.size,
            ));
            self.selected_proxy_scope = Some(SelectedProxyScope {
                root: self.project_root.clone(),
                scan_generation: self.scan_generation,
                source,
                cache,
                start_chunk,
            });
        }
        if self.selected_proxy_pending() {
            self.pause_idle_proxy();
        }
        if let Some(worker) = &self.selected_proxy {
            // Playback and pause do not themselves block buffering. Only the
            // foreground still request or an active playback encoder preempts it.
            worker.set_foreground_busy(
                self.preview_request.is_some()
                    || self.playback_encoder_busy()
                    || self.export_job.is_some(),
            );
            context.request_repaint_after(if self.selected_proxy_pending() {
                Duration::from_millis(100)
            } else {
                Duration::from_secs(1)
            });
        }
    }

    fn pause_idle_proxy(&self) {
        if let Some(worker) = &self.idle_proxy {
            worker.set_foreground_busy(true);
        }
    }

    fn stop_idle_proxy(&mut self) {
        if let Some(worker) = self.idle_proxy.take() {
            worker.stop();
        }
        self.idle_proxy_scope = None;
    }

    fn set_idle_proxy_enabled(&mut self, enabled: bool) {
        let Some(root) = &self.project_root else {
            return;
        };
        let mut config = self.preferences.clone();
        config.proxy.idle_render = enabled;
        match config.save(root) {
            Ok(()) => {
                self.stop_idle_proxy();
                self.preferences = config;
            }
            Err(error) => self.message = format!("闲时代理设置保存失败：{error}"),
        }
    }

    fn update_idle_proxy(&mut self, context: &egui::Context) {
        if !self.preferences.proxy.idle_render
            || self.scanning
            || self.show_proxy_location
            || self.config_error.is_some()
        {
            self.stop_idle_proxy();
            return;
        }
        let (Some(root), Some(cache)) = (&self.project_root, &self.proxy_cache) else {
            self.stop_idle_proxy();
            return;
        };
        let size = ProxySize::for_preview_width(self.preview_available_width);
        let scope_matches = self.idle_proxy_scope.as_ref().is_some_and(|scope| {
            scope.root == *root
                && scope.scan_generation == self.scan_generation
                && Arc::ptr_eq(&scope.cache, cache)
                && scope.size == size
                && self
                    .items
                    .iter()
                    .filter(|item| item.media_type == folder::MediaType::Video)
                    .map(|item| (&item.absolute_path, item.size, item.modified))
                    .eq(scope
                        .sources
                        .iter()
                        .map(|source| (&source.path, source.bytes, source.modified)))
        });
        if !scope_matches {
            let scope = IdleProxyScope {
                root: root.clone(),
                scan_generation: self.scan_generation,
                cache: Arc::clone(cache),
                size,
                sources: self
                    .items
                    .iter()
                    .filter(|item| item.media_type == folder::MediaType::Video)
                    .map(ProxySource::from)
                    .collect(),
            };
            self.stop_idle_proxy();
            if scope.sources.is_empty() {
                return;
            }
            self.idle_proxy = Some(IdleProxyWorker::start(
                scope
                    .sources
                    .iter()
                    .map(|source| source.path.clone())
                    .collect(),
                Arc::clone(&scope.cache),
                scope.size,
            ));
            self.idle_proxy_scope = Some(scope);
        }
        if let Some(worker) = &self.idle_proxy {
            // A paused playback may still be finishing its current chunk.
            // Never wait for its process lock on the GUI thread.
            worker.set_foreground_busy(
                self.is_playing
                    || self.preview_request.is_some()
                    || self.autoplay_pending
                    || self.playback_encoder_busy()
                    || self.selected_proxy_pending()
                    || self.show_rules
                    || self.show_organize_plan
                    || self.export_job.is_some(),
            );
            context.request_repaint_after(Duration::from_secs(1));
        }
    }

    fn selected_proxy_source(&self) -> Option<BufferedProxySource> {
        self.selected
            .and_then(|index| self.items.get(index))
            .filter(|item| item.media_type == folder::MediaType::Video)
            .map(|item| BufferedProxySource {
                source: ProxySource::from(item),
                size: ProxySize::for_preview_width(self.preview_available_width),
            })
    }

    fn clear_buffered_ranges(&mut self) {
        self.buffered_generation = self.buffered_generation.wrapping_add(1);
        self.buffered_ranges.clear();
        self.buffered_source = None;
        self.buffered_cache = None;
        self.buffered_revision = None;
        self.buffered_request = None;
        self.buffered_error = None;
    }

    fn buffered_scope_matches(&self, source: &BufferedProxySource) -> bool {
        self.buffered_source.as_ref() == Some(source)
            && self.selected_proxy_source().as_ref() == Some(source)
            && self
                .buffered_cache
                .as_ref()
                .zip(self.proxy_cache.as_ref())
                .is_some_and(|(previous, current)| Arc::ptr_eq(previous, current))
    }

    fn update_buffered_ranges(&mut self, context: &egui::Context) {
        let scope = self.selected_proxy_source().zip(self.proxy_cache.clone());
        let Some((source, cache)) = scope.filter(|_| !self.scanning) else {
            if self.buffered_source.is_some() {
                self.clear_buffered_ranges();
            }
            return;
        };
        if !self.buffered_scope_matches(&source) {
            self.clear_buffered_ranges();
            self.buffered_source = Some(source.clone());
            self.buffered_cache = Some(Arc::clone(&cache));
        }
        let revision = cache.revision();
        if self.buffered_request.is_some() || self.buffered_revision == Some(revision) {
            return;
        }
        let generation = self.buffered_generation;
        self.buffered_request = Some((generation, revision));
        let sender = self.worker_sender.clone();
        let context = context.clone();
        thread::spawn(move || {
            // Capture revision before the filesystem snapshot. A concurrent
            // publication or eviction then forces another refresh afterward.
            let result = cache.completed_ranges(&source.source.path, source.size);
            let _ = sender.send(WorkerResult::ProxyRanges(
                generation, source, revision, result,
            ));
            context.request_repaint();
        });
    }

    fn new(creation_context: &eframe::CreationContext<'_>) -> Self {
        configure_chinese_font(&creation_context.egui_ctx);
        ui::configure(&creation_context.egui_ctx);
        Self::default()
    }

    fn selected_video_duration(&self) -> Option<f64> {
        let item = self.selected.and_then(|index| self.items.get(index))?;
        if item.media_type != folder::MediaType::Video {
            return None;
        }
        item.metadata
            .as_ref()?
            .duration_seconds
            .filter(|duration| duration.is_finite() && *duration > 0.0)
    }

    fn mark_video_range(&mut self, mark_in: bool) {
        let Some(duration) = self.selected_video_duration() else {
            self.message = "请先选择已读取时长的视频".into();
            return;
        };
        let selected_path = &self.items[self.selected.unwrap()].absolute_path;
        if self.split_source.as_ref() != Some(selected_path) {
            self.split_in = None;
            self.split_out = None;
            self.split_source = Some(selected_path.clone());
        }
        let position = if self.preview_path.as_ref() == Some(selected_path) {
            self.preview_seconds.clamp(0.0, duration)
        } else {
            0.0
        };
        if mark_in {
            self.split_in = Some(position);
        } else {
            self.split_out = Some(position);
        }
        if let (Some(start), Some(end)) = (self.split_in, self.split_out) {
            if start > end {
                std::mem::swap(&mut self.split_in, &mut self.split_out);
                self.message = format!("已自动交换入点和出点：{end:.3} → {start:.3} 秒");
                return;
            }
        }
        self.message = format!(
            "已标记{}：{position:.3} 秒",
            if mark_in { "入点 (I)" } else { "出点 (O)" }
        );
    }

    fn selected_video_range(&self) -> Option<(f64, f64)> {
        let duration = self.selected_video_duration()?;
        if self.split_source.as_ref() != Some(&self.items[self.selected?].absolute_path) {
            return None;
        }
        let (start, end) = (self.split_in?, self.split_out?);
        (start.is_finite() && end.is_finite() && start >= 0.0 && start < end && end <= duration)
            .then_some((start, end))
    }

    fn export_selected_range(&mut self, context: &egui::Context) {
        self.pause_idle_proxy();
        if let Some(worker) = &self.selected_proxy {
            worker.set_foreground_busy(true);
        }
        if self.export_job.is_some() {
            return;
        }
        let Some((start, end)) = self.selected_video_range() else {
            self.message = "请用 I / O 或标记按钮设置有效范围，出点必须晚于入点".into();
            return;
        };
        let source = self.items[self.selected.unwrap()].absolute_path.clone();
        let stem = source.file_stem().unwrap_or_default().to_string_lossy();
        let Some(destination) = rfd::FileDialog::new()
            .set_title("导出选中范围（保留原视频）")
            .add_filter("MP4 视频", &["mp4"])
            .set_file_name(format!("{stem}_{start:.3}-{end:.3}.mp4"))
            .save_file()
        else {
            return;
        };
        self.stop_playback();
        self.autoplay_pending = false;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let sender = self.worker_sender.clone();
        let context = context.clone();
        let worker = thread::spawn(move || {
            let result = folder::video_export::export_video_range(
                &source,
                &destination,
                start,
                end,
                &worker_cancel,
            );
            let _ = sender.send(WorkerResult::VideoExport(destination, result));
            context.request_repaint();
        });
        self.export_job = Some(VideoExportJob { cancel, worker });
        self.message = format!("正在导出 {start:.3}–{end:.3} 秒，原视频保持不变…");
    }

    fn load_tags(&mut self) {
        let Some(root) = &self.project_root else {
            return;
        };
        let result = (|| {
            if folder::project_storage::project_database_path(root).exists() {
                return folder::project_storage::open_project_database(root, None, None);
            }
            let registry_path = AppConfig::default_path()?;
            let mut registry = ProjectRegistry::load(registry_path.clone())?;
            let project = registry.register(root)?;
            let legacy_database = registry_path
                .parent()
                .unwrap()
                .join("projects")
                .join(project.id)
                .join("project.sqlite3");
            folder::project_storage::open_project_database(
                root,
                Some(&legacy_database),
                Some(&legacy_database.with_file_name("tags.tsv")),
            )
        })();
        match result {
            Ok((path, tags)) => {
                self.tags = tags;
                self.tag_load_error = None;
                self.message = "项目数据库已加载（.dit-folder/project.sqlite3）".into();
                self.tag_path = Some(path);
            }
            Err(error) => {
                self.tag_path = None;
                self.tags = TagStore::default();
                self.tag_load_error = Some(error.clone());
                self.message = format!("标签配置路径失败：{error}");
            }
        }
    }

    fn commit_tags(&mut self, mut next: TagStore) -> bool {
        let Some(path) = &self.tag_path else {
            self.message = "请先选择项目文件夹，或修复无法读取的标签配置".into();
            return false;
        };
        match next.save_sqlite_refresh(path) {
            Ok(()) => {
                self.tags = next;
                self.message = "标签、标记与显示名称已保存".into();
                true
            }
            Err(error) => {
                self.message = format!("标签保存失败：{error}");
                false
            }
        }
    }

    fn item_matches_search(&self, item: &folder::MediaItem) -> bool {
        if item.media_type == folder::MediaType::Unknown {
            return false;
        }
        let file_query = self.query.trim().to_lowercase();
        let tag_query = self.tag_query.trim().to_lowercase();
        let file_match = item
            .relative_path
            .to_string_lossy()
            .to_lowercase()
            .contains(&file_query)
            || self
                .tags
                .display_label(&item.relative_path)
                .is_some_and(|label| label.to_lowercase().contains(&file_query));
        let tag_match = self
            .tags
            .marks
            .get(&item.relative_path)
            .is_some_and(|mark| {
                self.tags
                    .path_names(&mark.category)
                    .into_iter()
                    .chain(self.tags.path_names(&mark.shot))
                    .any(|name| name.to_lowercase().contains(&tag_query))
            });
        let text_match = if file_query.is_empty() && tag_query.is_empty() {
            true
        } else {
            (!file_query.is_empty() && file_match) || (!tag_query.is_empty() && tag_match)
        };
        if !text_match {
            return false;
        }

        let date_from = self.date_from_query.trim();
        let date_to = self.date_to_query.trim();
        if (!date_from.is_empty() && !folder::file_ops::is_valid_manual_date(date_from))
            || (!date_to.is_empty() && !folder::file_ops::is_valid_manual_date(date_to))
            || (!date_from.is_empty() && !date_to.is_empty() && date_from > date_to)
        {
            return false;
        }
        if date_from.is_empty() && date_to.is_empty() {
            return true;
        }
        let Some(date) = item
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.capture_time.as_deref())
            .and_then(folder::file_ops::media_date_from_capture_time)
            .or_else(|| {
                item.modified
                    .and_then(folder::file_ops::media_date_from_modified)
            })
            .or_else(|| self.tags.manual_dates.get(&item.relative_path).cloned())
        else {
            return false;
        };
        (date_from.is_empty() || date.as_str() >= date_from)
            && (date_to.is_empty() || date.as_str() <= date_to)
    }

    fn import_tag_database(&mut self) {
        if self.tag_path.is_none() {
            self.message = "请先打开项目，再导入标签数据库".into();
            return;
        }
        let Some(source) = rfd::FileDialog::new()
            .set_title("导入 SQLite 标签数据库")
            .add_filter("SQLite 数据库", &["sqlite3", "sqlite", "db"])
            .pick_file()
        else {
            return;
        };
        match TagStore::load_sqlite_readonly(&source) {
            Ok(imported) => {
                if self.commit_tags(imported) {
                    self.draft_rule = empty_rule(TagTree::Category, None);
                    self.message = format!("已导入标签数据库：{}", source.display());
                }
            }
            Err(error) => self.message = format!("导入失败：{error}"),
        }
    }

    fn export_tag_database(&mut self) {
        if self.tag_path.is_none() {
            self.message = "请先打开项目，再导出标签数据库".into();
            return;
        }
        let Some(destination) = rfd::FileDialog::new()
            .set_title("导出 SQLite 标签数据库")
            .add_filter("SQLite 数据库", &["sqlite3", "sqlite", "db"])
            .set_file_name("folder-dit.sqlite3")
            .save_file()
        else {
            return;
        };
        match self.tags.save_sqlite(&destination) {
            Ok(()) => self.message = format!("标签数据库已导出：{}", destination.display()),
            Err(error) => self.message = format!("导出失败：{error}"),
        }
    }

    fn prepare_organization(&mut self) {
        let Some(root) = self.project_root.clone() else {
            self.message = "请先打开项目，再整理素材目录".into();
            return;
        };
        let mut items = self.items.clone();
        items.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
        let mut reserved = HashSet::new();
        self.organize_plan.clear();
        for item in items {
            let mut folders = Vec::new();
            if let Some(mark) = self.tags.marks.get(&item.relative_path) {
                if !mark.category.is_empty() {
                    folders.extend(
                        self.tags
                            .path_names(&mark.category)
                            .iter()
                            .map(|name| safe_filename_component(name)),
                    );
                    folders.extend(
                        self.tags
                            .path_names(&mark.shot)
                            .iter()
                            .map(|name| safe_filename_component(name)),
                    );
                }
            }
            let mut requested = root.clone();
            for folder in folders {
                requested.push(folder);
            }
            let filename = item
                .absolute_path
                .file_name()
                .map(PathBuf::from)
                .unwrap_or_default();
            requested.push(filename);
            let unchanged = requested == item.absolute_path;
            let mut destination = requested.clone();
            if !unchanged {
                let mut suffix = 1_u64;
                while destination.exists()
                    || reserved.contains(&destination.to_string_lossy().to_lowercase())
                {
                    let parent = requested.parent().unwrap_or(&root);
                    let stem = requested.file_stem().unwrap_or_default().to_string_lossy();
                    let extension = requested.extension().map(|value| value.to_string_lossy());
                    let name = extension.map_or_else(
                        || format!("{stem}_{suffix}"),
                        |extension| format!("{stem}_{suffix}.{extension}"),
                    );
                    destination = parent.join(name);
                    suffix += 1;
                }
            }
            reserved.insert(destination.to_string_lossy().to_lowercase());

            let state = if unchanged {
                Ok(())
            } else if !item.absolute_path.is_file() {
                Err("源素材不存在或不是普通文件".into())
            } else {
                let mut writable_parent = destination.parent().unwrap_or(&root);
                while !writable_parent.exists() {
                    if let Some(parent) = writable_parent.parent() {
                        writable_parent = parent;
                    } else {
                        break;
                    }
                }
                match std::fs::metadata(writable_parent) {
                    Ok(metadata) if metadata.permissions().readonly() => {
                        Err(format!("目标目录不可写：{}", writable_parent.display()))
                    }
                    Ok(_) => Ok(()),
                    Err(error) => Err(format!("无法检查目标目录权限：{error}")),
                }
            };
            self.organize_plan.push(OrganizeMove {
                source: item.absolute_path,
                destination,
                state,
            });
        }
        self.show_organize_plan = true;
    }

    fn execute_organization(&mut self, context: &egui::Context) {
        let (Some(root), Some(database)) = (self.project_root.clone(), self.tag_path.clone())
        else {
            self.message = "请先打开项目，再整理素材目录".into();
            return;
        };
        self.stop_idle_proxy();
        self.clear_buffered_ranges();
        self.stop_playback();
        self.preview_path = None;
        self.preview_request = None;
        self.preview_texture = None;
        self.playback_texture = None;
        let mut moved = 0_usize;
        let mut failed = 0_usize;
        for operation in self.organize_plan.clone() {
            let old_relative = operation
                .source
                .strip_prefix(&root)
                .unwrap_or(&operation.source)
                .to_path_buf();
            let new_relative = operation
                .destination
                .strip_prefix(&root)
                .unwrap_or(&operation.destination)
                .to_path_buf();
            if operation.source == operation.destination {
                continue;
            }
            let log_id = match TagStore::log_directory_operation(
                &database,
                &old_relative,
                &new_relative,
                "planned",
                operation.state.as_ref().err().map(String::as_str),
            ) {
                Ok(id) => id,
                Err(error) => {
                    failed += 1;
                    self.message = format!(
                        "无法写入整理日志，已跳过 {}：{error}",
                        old_relative.display()
                    );
                    continue;
                }
            };
            if let Err(error) = operation.state {
                let _ =
                    TagStore::update_directory_operation(&database, log_id, "failed", Some(&error));
                failed += 1;
                continue;
            }
            if let Some(parent) = operation.destination.parent()
                && let Err(error) = std::fs::create_dir_all(parent)
            {
                let _ = TagStore::update_directory_operation(
                    &database,
                    log_id,
                    "failed",
                    Some(&error.to_string()),
                );
                failed += 1;
                continue;
            }
            if let Err(error) = folder::file_ops::move_file_without_overwrite(
                &operation.source,
                &operation.destination,
            ) {
                let _ = TagStore::update_directory_operation(
                    &database,
                    log_id,
                    "failed",
                    Some(&error.to_string()),
                );
                failed += 1;
                continue;
            }
            let mut next = self.tags.clone();
            next.relocate_media_record(&old_relative, new_relative);
            if !self.commit_tags(next) {
                match folder::file_ops::move_file_without_overwrite(
                    &operation.destination,
                    &operation.source,
                ) {
                    Ok(()) => {
                        let _ = TagStore::update_directory_operation(
                            &database,
                            log_id,
                            "failed",
                            Some("数据库保存失败，文件已回滚"),
                        );
                    }
                    Err(error) => {
                        let reason = format!("数据库保存失败，文件回滚失败：{error}");
                        let _ = TagStore::update_directory_operation(
                            &database,
                            log_id,
                            "failed",
                            Some(&reason),
                        );
                        self.message = reason;
                    }
                }
                failed += 1;
                continue;
            }
            if let Err(error) =
                TagStore::update_directory_operation(&database, log_id, "moved", None)
            {
                self.message = format!("素材已移动但整理日志更新失败：{error}");
            }
            moved += 1;
        }
        self.show_organize_plan = false;
        self.message = format!("目录整理完成：移动 {moved} 个，失败 {failed} 个，未移动项保留原位");
        self.scan_current_project(context);
    }

    fn apply_tag(&mut self, media: &std::path::Path, id: u64) {
        let mut next = self.tags.clone();
        match next.apply(media, id) {
            Ok(()) => {
                self.commit_tags(next);
            }
            Err(error) => self.message = error,
        }
    }

    fn generated_display_label(&self, item: &folder::MediaItem) -> Result<String, String> {
        let mark = self
            .tags
            .marks
            .get(&item.relative_path)
            .filter(|mark| !mark.category.is_empty())
            .ok_or("请先完成分类标记，再生成显示名称；镜头类别为可选项")?;
        if item.media_type == folder::MediaType::Video
            && item.metadata.is_none()
            && self.pending_probes.contains(&item.absolute_path)
        {
            return Err("正在读取视频拍摄时间，请稍后再生成显示名称".into());
        }
        let date = item
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.capture_time.as_deref())
            .and_then(folder::file_ops::media_date_from_capture_time)
            .or_else(|| {
                item.modified
                    .and_then(folder::file_ops::media_date_from_modified)
            })
            .or_else(|| self.tags.manual_dates.get(&item.relative_path).cloned())
            .ok_or("素材没有可用日期，无法生成显示名称")?;
        let category = self.tags.path_names(&mark.category).join("-");
        let shot = self.tags.path_names(&mark.shot).join("-");
        if category.is_empty() {
            return Err("分类路径无效，无法生成显示名称".into());
        }
        // Keep legacy stems for files physically renamed by older releases. New labels
        // never change either the source path or that historical record.
        let original_stem = self
            .tags
            .original_names
            .get(&item.relative_path)
            .cloned()
            .or_else(|| {
                item.absolute_path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
            })
            .filter(|stem| !stem.is_empty())
            .ok_or("无法读取素材原始名称")?;
        let category = safe_filename_component(&category);
        let original_stem = safe_filename_component(&original_stem);
        let base = if shot.is_empty() {
            format!("{date}_{category}_{original_stem}")
        } else {
            format!(
                "{date}_{category}_{}_{original_stem}",
                safe_filename_component(&shot)
            )
        };
        Ok(item.absolute_path.extension().map_or_else(
            || base.clone(),
            |extension| format!("{base}.{}", extension.to_string_lossy()),
        ))
    }

    fn rename_selected(&mut self) {
        let Some(index) = self.selected else {
            self.message = "请先选择一个素材，再按 R 生成显示名称".into();
            return;
        };
        if self.project_root.is_none() || self.tag_path.is_none() {
            self.message = "请先打开项目，再生成显示名称".into();
            return;
        }
        let Some(item) = self.items.get(index) else {
            self.message = "当前素材不存在，请刷新项目".into();
            return;
        };
        let label = match self.generated_display_label(item) {
            Ok(label) => label,
            Err(error) => {
                self.message = error;
                return;
            }
        };
        let mut next = self.tags.clone();
        next.display_labels
            .insert(item.relative_path.clone(), label.clone());
        if self.commit_tags(next) {
            self.message = format!("已保存显示名称：{label}（原文件名未改变）");
        }
    }

    fn rename_all(&mut self, context: &egui::Context) {
        if self.project_root.is_none() || self.tag_path.is_none() {
            self.message = "请先打开项目，再批量生成显示名称".into();
            return;
        }
        let candidates: Vec<_> = self
            .items
            .iter()
            .filter(|item| {
                self.tags
                    .marks
                    .get(&item.relative_path)
                    .is_some_and(|mark| !mark.category.is_empty())
            })
            .collect();
        if candidates.iter().any(|item| {
            item.media_type == folder::MediaType::Video
                && item.metadata.is_none()
                && self.pending_probes.contains(&item.absolute_path)
        }) {
            self.message = "正在读取已分类视频的拍摄时间，请稍后再批量生成显示名称".into();
            return;
        }
        let mut next = self.tags.clone();
        let mut saved = 0;
        let mut errors = Vec::new();
        for item in &candidates {
            match self.generated_display_label(item) {
                Ok(label) => {
                    next.display_labels
                        .insert(item.relative_path.clone(), label);
                    saved += 1;
                }
                Err(error) => errors.push(format!("{}：{error}", item.relative_path.display())),
            }
        }
        let unclassified = self.items.len().saturating_sub(candidates.len());
        // Publish all new mappings together; a failed save leaves every previous
        // label in memory and on disk intact. Playback and source paths stay valid.
        if saved > 0 && !self.commit_tags(next) {
            return;
        }
        self.message = format!(
            "显示名称已保存 {saved} 个，未完成 {} 个，未分类跳过 {unclassified} 个；原文件名未改变{}",
            errors.len(),
            errors
                .first()
                .map_or(String::new(), |error| format!("。{error}")),
        );
        context.request_repaint();
    }

    fn delete_selected(&mut self) {
        let Some(index) = self.selected else {
            self.message = "请先选择一个素材，再按 D 删除".into();
            return;
        };
        if self.project_root.is_none() || self.tag_path.is_none() {
            self.message = "请先打开项目，再删除素材".into();
            return;
        }
        let Some(item) = self.items.get(index).cloned() else {
            self.message = "当前素材不存在，请刷新项目".into();
            return;
        };
        self.stop_idle_proxy();
        self.clear_buffered_ranges();
        self.stop_playback();
        self.preview_path = None;
        self.preview_texture = None;
        self.playback_texture = None;
        if let Err(error) = folder::file_ops::move_to_trash(&item.absolute_path) {
            self.message = format!("删除失败，素材仍保留在原位置：{error}");
            return;
        }
        let mut next = self.tags.clone();
        next.forget_media(&item.relative_path);
        let saved = self.commit_tags(next);
        self.items.remove(index);
        self.selected = if self.items.is_empty() {
            None
        } else {
            Some(index.min(self.items.len() - 1))
        };
        self.stop_playback();
        self.preview_path = None;
        self.preview_request = None;
        self.preview_texture = None;
        self.playback_texture = None;
        self.selected_at = None;
        if saved {
            self.message = format!("已移入回收站：{}", item.relative_path.display());
        } else {
            self.message = format!(
                "素材已移入回收站，但数据库更新失败，旧记录保留：{}",
                item.relative_path.display()
            );
        }
    }

    fn tag_depth(&self, id: u64) -> usize {
        let mut depth = 0;
        let mut current = self
            .tags
            .rules
            .iter()
            .find(|r| r.id == id)
            .and_then(|r| r.parent);
        while let Some(parent) = current {
            depth += 1;
            current = self
                .tags
                .rules
                .iter()
                .find(|r| r.id == parent)
                .and_then(|r| r.parent);
            if depth > self.tags.rules.len() {
                break;
            }
        }
        depth
    }

    fn show_tag_rules(&mut self, context: &egui::Context) {
        if !self.show_rules {
            return;
        }
        if self.project_root.is_none() || self.tag_path.is_none() {
            self.show_rules = false;
            self.message = "请先打开项目，再创建或编辑标签规则".into();
            return;
        }
        let mut open = self.show_rules;
        egui::Window::new("标签规则与快捷键")
            .open(&mut open)
            .default_size([800.0, 600.0])
            .constrain_to(context.screen_rect().shrink(16.0))
            .vscroll(true)
            .resizable(true)
            .show(context, |ui| {
                ui.label("分类和镜头类别使用独立标签树。选择左侧标签可编辑；新增根标签或子标签后，在右侧填写并保存。");
                ui.label("快捷键支持 A–Z、0–9 和 Ctrl / Alt / Shift / Cmd 组合。R 用于生成显示名称，D 用于删除，不能分配给标签。");
                ui.add_space(8.0);
                ui.columns(2, |columns| {
                    columns[0].group(|ui| {
                        ui.heading("标签列表");
                        egui::ScrollArea::vertical().max_height(520.0).show(ui, |ui| {
                            for (tree, title) in [(TagTree::Category, "分类"), (TagTree::Shot, "镜头类别")] {
                                ui.separator();
                                ui.horizontal(|ui| {
                                    ui.heading(title);
                                    if ui::small_button(ui, "＋ 根标签").clicked() {
                                        self.draft_rule = empty_rule(tree, None);
                                    }
                                });
                                let mut rules: Vec<_> = self.tags.rules.iter().filter(|rule| rule.tree == tree).cloned().collect();
                                rules.sort_by_key(|rule| (self.tag_depth(rule.id), rule.order, rule.id));
                                for rule in rules {
                                    ui.horizontal(|ui| {
                                        ui.add_space((self.tag_depth(rule.id) * 16) as f32);
                                        let shortcut = rule.shortcut.as_deref().map(|key| format!("  [{key}]")).unwrap_or_default();
                                        if ui.selectable_label(self.draft_rule.id == rule.id, format!("{}{}", rule.name, shortcut)).clicked() {
                                            self.draft_rule = rule.clone();
                                        }
                                        if ui::small_button(ui, "＋ 子级").on_hover_text("在此标签下新增子标签").clicked() {
                                            self.draft_rule = empty_rule(tree, Some(rule.id));
                                        }
                                    });
                                }
                            }
                        });
                    });
                    columns[1].group(|ui| {
                        ui.heading(if self.draft_rule.id == 0 { "新建标签" } else { "编辑标签" });
                        ui.label(if self.draft_rule.id == 0 { "填写标签信息后点击“保存标签”。" } else { "修改后保存会立即更新项目数据库。" });
                        ui.add_space(6.0);
                        egui::Grid::new("tag-rule-editor")
                            .num_columns(2)
                            .spacing([12.0, 12.0])
                            .show(ui, |ui| {
                                ui.label("所属树");
                                ui.label(match self.draft_rule.tree { TagTree::Category => "分类", TagTree::Shot => "镜头类别" });
                                ui.end_row();
                                ui.label("名称");
                                ui.add(egui::TextEdit::singleline(&mut self.draft_rule.name).desired_width(250.0));
                                ui.end_row();
                                ui.label("上级标签");
                                let parent_name = self.draft_rule.parent.and_then(|id| self.tags.rules.iter().find(|r| r.id == id)).map(|r| r.name.as_str()).unwrap_or("根标签");
                                egui::ComboBox::from_id_salt("rule-parent").selected_text(parent_name).show_ui(ui, |ui| {
                                    ui.selectable_value(&mut self.draft_rule.parent, None, "根标签");
                                    for rule in self.tags.rules.iter().filter(|r| r.tree == self.draft_rule.tree && r.id != self.draft_rule.id) {
                                        ui.selectable_value(&mut self.draft_rule.parent, Some(rule.id), &rule.name);
                                    }
                                });
                                ui.end_row();
                                ui.label("快捷键");
                                let mut shortcut = self.draft_rule.shortcut.clone().unwrap_or_default();
                                if ui.add(egui::TextEdit::singleline(&mut shortcut).desired_width(150.0)).changed() {
                                    self.draft_rule.shortcut = Some(shortcut);
                                }
                                ui.end_row();
                                ui.label("排序顺序");
                                ui.add(egui::DragValue::new(&mut self.draft_rule.order));
                                ui.end_row();
                                ui.label("极短素材提示");
                                egui::ComboBox::from_id_salt("short-rule")
                                    .selected_text(match self.draft_rule.ignore_short_media { None => "继承上级", Some(true) => "忽略提示", Some(false) => "显示提示" })
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(&mut self.draft_rule.ignore_short_media, None, "继承上级");
                                        ui.selectable_value(&mut self.draft_rule.ignore_short_media, Some(true), "忽略提示");
                                        ui.selectable_value(&mut self.draft_rule.ignore_short_media, Some(false), "显示提示");
                                    });
                                ui.end_row();
                            });
                        if self.draft_rule.shortcut.as_ref().is_some_and(|key| !key.trim().is_empty()) {
                            if matches!(self.draft_rule.shortcut.as_deref(), Some("I" | "O")) {
                                ui.colored_label(egui::Color32::LIGHT_RED, "I / O 用于视频入点和出点，请选择其他标签快捷键");
                            }
                            if let Err(error) = validate_shortcut(self.draft_rule.shortcut.as_deref().unwrap()) {
                                ui.colored_label(egui::Color32::LIGHT_RED, error);
                            }
                        }
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            if ui::button(ui, "保存标签").clicked() {
                                let mut next = self.tags.clone();
                                let mut draft = self.draft_rule.clone();
                                draft.name = draft.name.trim().to_string();
                                draft.shortcut = draft.shortcut.map(|key| key.trim().to_string()).filter(|key| !key.is_empty());
                                let result = if matches!(draft.shortcut.as_deref(), Some("I" | "O"))
                                    && !self.tags.rules.iter().any(|old| old.id == draft.id && old.shortcut == draft.shortcut) {
                                    Err("I / O 已用于视频范围标记，请选择其他快捷键".into())
                                } else { next.upsert(draft) };
                                match result {
                                    Ok(id) => if self.commit_tags(next) {
                                        self.draft_rule = self.tags.rules.iter().find(|r| r.id == id).unwrap().clone();
                                    },
                                    Err(error) => self.message = format!("规则未保存：{error}"),
                                }
                            }
                            if self.draft_rule.id != 0 && ui::button(ui, "删除此标签及子级").clicked() {
                                let mut next = self.tags.clone();
                                match next.delete(self.draft_rule.id) {
                                    Ok(()) => if self.commit_tags(next) { self.draft_rule = empty_rule(TagTree::Category, None); },
                                    Err(error) => self.message = error,
                                }
                            }
                        });
                        if self.draft_rule.id != 0 {
                            ui.label("删除会同时移除子标签及素材上的对应标记。");
                        }
                    });
                });
            });
        self.show_rules = open;
    }

    fn show_organize_plan(&mut self, context: &egui::Context) {
        if !self.show_organize_plan {
            return;
        }
        let mut open = self.show_organize_plan;
        let mut close_requested = false;
        egui::Window::new("按分类与镜头整理目录")
            .open(&mut open)
            .default_size([820.0, 560.0])
            .resizable(true)
            .show(context, |ui| {
                ui.add(egui::Label::new("先预览完整移动计划，再执行。目标目录按“分类层级 / 镜头类别层级”生成；镜头类别可选，未完成分类的素材保留在项目根目录。").wrap());
                ui.add(egui::Label::new("同名文件会自动追加 _1、_2 等序号，不会覆盖已有素材。移动记录会写入项目 SQLite 数据库。").wrap());
                let ready = self.organize_plan.iter().filter(|entry| entry.state.is_ok() && entry.source != entry.destination).count();
                let unchanged = self.organize_plan.iter().filter(|entry| entry.source == entry.destination).count();
                let blocked = self.organize_plan.iter().filter(|entry| entry.state.is_err()).count();
                ui.add_space(6.0);
                ui.label(format!("计划 {} 项：可移动 {}，已在目标位置 {}，预检受阻 {}", self.organize_plan.len(), ready, unchanged, blocked));
                ui.separator();
                egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                    egui::Grid::new("organize-plan-grid").striped(true).show(ui, |ui| {
                        ui.strong("当前路径");
                        ui.strong("目标路径");
                        ui.strong("状态");
                        ui.end_row();
                        let root = self.project_root.as_deref();
                        for entry in &self.organize_plan {
                            let source = root.and_then(|path| entry.source.strip_prefix(path).ok()).unwrap_or(&entry.source);
                            let destination = root.and_then(|path| entry.destination.strip_prefix(path).ok()).unwrap_or(&entry.destination);
                            ui.label(source.display().to_string()).on_hover_text(source.display().to_string());
                            ui.label(destination.display().to_string()).on_hover_text(destination.display().to_string());
                            let (label, color) = if entry.source == entry.destination {
                                ("无需移动".to_string(), egui::Color32::GRAY)
                            } else if let Err(error) = &entry.state {
                                (error.clone(), egui::Color32::LIGHT_RED)
                            } else {
                                ("待整理".to_string(), egui::Color32::LIGHT_GREEN)
                            };
                            ui.colored_label(color, label);
                            ui.end_row();
                        }
                    });
                });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui::button(ui, "重新生成计划").clicked() {
                        self.prepare_organization();
                    }
                    if ui.add_enabled(ready > 0, ui::PressButton::new("执行可移动项")).clicked() {
                        self.execute_organization(context);
                    }
                    if ui::button(ui, "关闭").clicked() {
                        close_requested = true;
                    }
                });
            });
        self.show_organize_plan = open && !close_requested;
    }
}

impl eframe::App for FolderApp {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_workers(context);
        self.handle_keyboard(context);
        self.poll_playback(context);
        self.update_preview(context);
        self.show_workspace(context);
        self.show_tag_rules(context);
        self.show_organize_plan(context);
        self.proxy_location_dialog(context);
        self.update_selected_proxy(context);
        self.update_idle_proxy(context);
    }
}

impl FolderApp {
    pub fn show_workspace(&mut self, context: &egui::Context) {
        egui::TopBottomPanel::top("toolbar").show(context, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.heading("Folder DIT");
                ui.separator();
                if button(ui, "选择项目文件夹").clicked() {
                    self.choose_project_folder(context);
                }
                if ui
                    .add_enabled(
                        self.project_root.is_some() && !self.scanning,
                        PressButton::new("刷新扫描"),
                    )
                    .clicked()
                {
                    self.scan_current_project(context);
                }
                let rules_button = ui
                    .add_enabled(
                        self.project_root.is_some() && self.tag_path.is_some(),
                        PressButton::new("标签规则"),
                    )
                    .on_hover_text("请先打开项目文件夹");
                if rules_button.clicked() {
                    self.show_rules = true;
                }
                if ui
                    .add_enabled(
                        self.project_root.is_some() && self.tag_path.is_some(),
                        PressButton::new("导入 SQLite"),
                    )
                    .on_hover_text(
                        "用 SQLite 数据库中的标签规则、素材标记和显示名称映射替换当前项目数据",
                    )
                    .clicked()
                {
                    self.import_tag_database();
                }
                if ui
                    .add_enabled(
                        self.project_root.is_some() && self.tag_path.is_some(),
                        PressButton::new("导出 SQLite"),
                    )
                    .on_hover_text("导出标签、快捷键、素材标记和文件名与显示名称的映射")
                    .clicked()
                {
                    self.export_tag_database();
                }
                ui.separator();
                if ui
                    .add_enabled(
                        self.project_root.is_some() && self.config_error.is_none(),
                        egui::Checkbox::new(&mut self.preferences.autoplay, "自动播放视频"),
                    )
                    .on_hover_text(
                        "选择视频后自动播放；关闭后显示静态预览，点击播放开始。设置会保存在本机。",
                    )
                    .changed()
                {
                    self.autoplay_pending = false;
                    if !self.preferences.autoplay && self.is_playing {
                        if let Some(playback) = &self.playback {
                            playback.control.pause();
                            while playback.receiver.try_recv().is_ok() {}
                        }
                        self.is_playing = false;
                    }
                    if let Some(root) = &self.project_root {
                        if let Err(error) = self.preferences.save(root) {
                            self.message = format!("播放设置保存失败：{error}");
                        }
                    }
                }
                if ui
                    .add_enabled(self.project_root.is_some(), PressButton::new("代理位置"))
                    .clicked()
                {
                    self.stop_playback();
                    self.stop_idle_proxy();
                    self.show_proxy_location = true;
                }
                let mut idle_render = self.preferences.proxy.idle_render;
                if ui
                    .add_enabled(
                        self.project_root.is_some() && self.config_error.is_none(),
                        egui::Checkbox::new(&mut idle_render, "闲时准备代理"),
                    )
                    .on_hover_text("系统闲置 60 秒后逐个准备项目视频；操作电脑或预览播放时暂停。设置保存在此项目。")
                    .changed()
                {
                    self.set_idle_proxy_enabled(idle_render);
                }
                if ui.checkbox(&mut self.ui_state.reduced_motion, "减少动态效果")
                    .on_hover_text("关闭按压缩放和界面过渡，保留即时颜色反馈；仅影响本次窗口")
                    .changed() {
                    let time = if self.ui_state.reduced_motion { 0.0 } else { 0.12 };
                    context.all_styles_mut(|style| style.animation_time = time);
                }
                ui.separator();
                ui.label("项目：");
                self.text_input_focused = ui
                    .add_sized(
                        [360.0, 24.0],
                        egui::TextEdit::singleline(&mut self.project_input)
                            .hint_text("尚未选择项目文件夹"),
                    )
                    .has_focus();
            });
        });

        egui::TopBottomPanel::bottom("status").show(context, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(&self.message);
                if let Some(job) = &self.export_job {
                    ui.spinner();
                    if ui
                        .add_enabled(
                            !job.cancel.load(Ordering::Relaxed),
                            PressButton::new("取消导出"),
                        )
                        .clicked()
                    {
                        job.cancel.store(true, Ordering::Relaxed);
                        self.message = "正在取消导出…".into();
                    }
                }
                if self.selected_proxy_pending() {
                    ui.separator();
                    let status = match self.selected_proxy.as_ref().unwrap().status() {
                        IdleProxyStatus::Preparing { chunk, .. } => {
                            format!("当前视频缓冲：第 {} 段", chunk + 1)
                        }
                        _ => "当前视频缓冲：等待预览".into(),
                    };
                    let start_chunk = self
                        .selected_proxy_scope
                        .as_ref()
                        .map_or(0, |scope| scope.start_chunk);
                    ui.label(status).on_hover_text(format!(
                        "从第 {} 段向后准备代理，暂停播放时仍会继续。",
                        start_chunk + 1
                    ));
                }
                if let Some(worker) = &self.idle_proxy {
                    ui.separator();
                    let status = match worker.status() {
                        IdleProxyStatus::Waiting => "闲时代理：等待系统闲置".into(),
                        IdleProxyStatus::Preparing { file, chunk } => format!(
                            "闲时代理：{} · 第 {} 段",
                            file.file_name().unwrap_or_default().to_string_lossy(),
                            chunk + 1,
                        ),
                        IdleProxyStatus::CacheFull => "闲时代理：缓存已满".into(),
                        IdleProxyStatus::Complete => "闲时代理：已完成".into(),
                        IdleProxyStatus::Error { file, message } => format!(
                            "闲时代理：{} · {message}",
                            file.file_name().unwrap_or_default().to_string_lossy(),
                        ),
                    };
                    ui.label(status);
                }
                if let Some(root) = &self.project_root {
                    ui.separator();
                    ui.label(format!("素材 {} 个", self.items.len()));
                    ui.separator();
                    ui.monospace(root.display().to_string());
                }
            });
        });

        egui::SidePanel::left("media_list")
            .resizable(true)
            .default_width(390.0)
            .show(context, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("素材区");
                    let before = self.preferences.file_view;
                    ui.selectable_value(&mut self.preferences.file_view, FileView::Tree, "目录树");
                    ui.selectable_value(&mut self.preferences.file_view, FileView::List, "列表");
                    if before != self.preferences.file_view {
                        self.scroll_to_selected = true;
                        if self.config_error.is_none() {
                            if let Some(root) = &self.project_root {
                                if let Err(error) = self.preferences.save(root) {
                                    self.message = format!("视图设置保存失败：{error}");
                                }
                            }
                        }
                    }
                });
                if self.preferences.file_view == FileView::Tree {
                    if let Some(root) = &self.project_root {
                        ui.strong(root.file_name().unwrap_or_default().to_string_lossy());
                    }
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            self.project_root.is_some() && self.selected.is_some(),
                            PressButton::new("生成名称 (R)"),
                        )
                        .on_hover_text("生成显示名称并保存到 SQLite，原文件名不变")
                        .clicked()
                    {
                        self.rename_selected();
                    }
                    let probe_in_progress = self.items.iter().any(|item| {
                        item.media_type == folder::MediaType::Video
                            && item.metadata.is_none()
                            && self.pending_probes.contains(&item.absolute_path)
                            && self
                                .tags
                                .marks
                                .get(&item.relative_path)
                                .is_some_and(|mark| !mark.category.is_empty())
                    });
                    if ui
                        .add_enabled(
                            self.project_root.is_some()
                                && self.tag_path.is_some()
                                && !self.scanning
                                && !probe_in_progress,
                            PressButton::new("批量生成名称"),
                        )
                        .on_hover_text(
                            "按当前标记生成所有已分类素材的显示名称，仅保存到 SQLite，原文件名不变",
                        )
                        .clicked()
                    {
                        self.rename_all(context);
                    }
                });
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            self.selected_video_range().is_some() && self.export_job.is_none(),
                            PressButton::new("分割视频"),
                        )
                        .on_hover_text("用 I / O 标记入点和出点，再导出选中范围为新 MP4")
                        .clicked()
                    {
                        self.export_selected_range(context);
                    }
                    if ui
                        .add_enabled(
                            self.project_root.is_some() && self.selected.is_some(),
                            PressButton::new("移入回收站 (D)"),
                        )
                        .clicked()
                    {
                        self.delete_selected();
                    }
                });
                ui.add_space(6.0);
                self.text_input_focused |= ui
                    .add(
                        egui::TextEdit::singleline(&mut self.query)
                            .hint_text("搜索文件名或显示名称"),
                    )
                    .has_focus();
                self.text_input_focused |= ui
                    .add(
                        egui::TextEdit::singleline(&mut self.tag_query)
                            .hint_text("搜索已应用的分类或镜头标签"),
                    )
                    .has_focus();
                ui.horizontal(|ui| {
                    ui.label("日期");
                    self.text_input_focused |= ui
                        .add_sized(
                            [106.0, 28.0],
                            egui::TextEdit::singleline(&mut self.date_from_query)
                                .hint_text("起始 YYYYMMDD"),
                        )
                        .has_focus();
                    ui.label("至");
                    self.text_input_focused |= ui
                        .add_sized(
                            [106.0, 28.0],
                            egui::TextEdit::singleline(&mut self.date_to_query)
                                .hint_text("结束 YYYYMMDD"),
                        )
                        .has_focus();
                    if small_button(ui, "清除").clicked() {
                        self.query.clear();
                        self.tag_query.clear();
                        self.date_from_query.clear();
                        self.date_to_query.clear();
                    }
                });
                let invalid_from = !self.date_from_query.trim().is_empty()
                    && !folder::file_ops::is_valid_manual_date(self.date_from_query.trim());
                let invalid_to = !self.date_to_query.trim().is_empty()
                    && !folder::file_ops::is_valid_manual_date(self.date_to_query.trim());
                if invalid_from || invalid_to {
                    ui.colored_label(error_color(ui), "日期请使用有效的 YYYYMMDD 格式");
                } else if !self.date_from_query.trim().is_empty()
                    && !self.date_to_query.trim().is_empty()
                    && self.date_from_query > self.date_to_query
                {
                    ui.colored_label(error_color(ui), "起始日期不能晚于结束日期");
                }
                ui.add_space(6.0);

                let visible_items: Vec<(usize, String)> = self
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| self.item_matches_search(item))
                    .map(|(index, item)| (index, item.relative_path.display().to_string()))
                    .collect();

                if visible_items.is_empty() {
                    ui.centered_and_justified(|ui| {
                        ui.label(if self.scanning {
                            "正在扫描素材…"
                        } else if !self.items.is_empty() {
                            "没有匹配的素材，请调整搜索或点击“清除”"
                        } else {
                            "暂无素材"
                        });
                    });
                } else {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        if self.preferences.file_view == FileView::Tree {
                            let tree =
                                MediaTree::from_paths(visible_items.iter().map(|(index, _)| {
                                    (*index, self.items[*index].relative_path.as_path())
                                }));
                            self.show_media_tree(ui, context, &tree);
                        } else {
                            for (index, name) in visible_items {
                                self.show_media_row(ui, context, index, name);
                            }
                        }
                    });
                }
            });

        egui::CentralPanel::default().show(context, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.preview_available_width = ui.available_width().min(960.0);
                    self.update_buffered_ranges(context);
                    if let Some(index) = self.selected {
                        if let Some(item) = self.items.get(index).cloned() {
                            ui.heading("预览区");
                            ui.add_space(12.0);
                            let preview_width = ui.available_width().min(960.0);
                            let texture = self
                                .playback_texture
                                .as_ref()
                                .or(self.preview_texture.as_ref());
                            let aspect = texture.map_or(16.0 / 9.0, |texture| {
                                let size = texture.size();
                                size[0] as f32 / size[1].max(1) as f32
                            });
                            let image_width = preview_width.min(540.0 * aspect);
                            let preview_size = egui::vec2(image_width, image_width / aspect);
                            let sense = if item.media_type == folder::MediaType::Video {
                                egui::Sense::click()
                            } else {
                                egui::Sense::hover()
                            };
                            let (rect, preview_response) =
                                ui.allocate_exact_size(preview_size, sense);
                            let image_rect =
                                egui::Rect::from_center_size(rect.center(), preview_size);
                            if let Some(texture) = texture {
                                ui.painter().image(
                                    texture.id(),
                                    image_rect,
                                    egui::Rect::from_min_max(
                                        egui::Pos2::ZERO,
                                        egui::pos2(1.0, 1.0),
                                    ),
                                    egui::Color32::WHITE,
                                );
                            } else {
                                ui.painter()
                                    .rect_filled(rect, 4.0, egui::Color32::from_gray(24));
                                let detail = if let Some(error) = &self.preview_error {
                                    error.as_str()
                                } else if item.media_type == folder::MediaType::Video {
                                    if self.is_playing {
                                        "正在启动播放…"
                                    } else {
                                        if self.proxy_cache.is_none() {
                                            "请先选择代理缓存位置"
                                        } else {
                                            "正在准备预览代理…"
                                        }
                                    }
                                } else {
                                    "当前素材暂无可用预览"
                                };
                                ui.painter().text(
                                    rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    detail,
                                    egui::FontId::proportional(18.0),
                                    if self.preview_error.is_some() {
                                        error_color(ui)
                                    } else {
                                        egui::Color32::GRAY
                                    },
                                );
                            }
                            if item.media_type == folder::MediaType::Video {
                                if preview_response.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if preview_response.clicked() {
                                    self.toggle_playback(&item, context);
                                }
                            }
                            if item.media_type == folder::MediaType::Video {
                                if let Some(duration) = item
                                    .metadata
                                    .as_ref()
                                    .and_then(|data| data.duration_seconds)
                                {
                                    let max_time = duration.max(0.0);
                                    let (in_point, out_point) = if self.split_source.as_ref()
                                        == Some(&item.absolute_path)
                                    {
                                        (self.split_in, self.split_out)
                                    } else {
                                        (None, None)
                                    };
                                    let response = egui::Frame::none()
                                        .fill(CANVAS)
                                        .rounding(8.0)
                                        .inner_margin(egui::Margin::symmetric(10.0, 6.0))
                                        .show(ui, |ui| {
                                            *ui.visuals_mut() =
                                                context.style_of(egui::Theme::Dark).visuals.clone();
                                            ui.visuals_mut().panel_fill = CANVAS;
                                            timeline::video_timeline(
                                                ui,
                                                &mut self.preview_seconds,
                                                max_time,
                                                in_point,
                                                out_point,
                                                &self.buffered_ranges,
                                            )
                                        })
                                        .inner;
                                    self.timeline_slider_id = Some(response.id);
                                    let mut seek_changed = response.changed();
                                    ui.horizontal(|ui| {
                                        ui.label("预览时间");
                                        let position = ui.add(
                                            egui::DragValue::new(&mut self.preview_seconds)
                                                .range(0.0..=max_time)
                                                .speed(0.01)
                                                .fixed_decimals(3)
                                                .suffix(" 秒"),
                                        );
                                        self.text_input_focused |= position.has_focus();
                                        seek_changed |= position.changed();
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.label(format!("总时长 {max_time:.3} 秒"));
                                            },
                                        );
                                    });
                                    let completed =
                                        buffered_seconds(&self.buffered_ranges, Some(duration));
                                    let percent = if max_time > 0.0 {
                                        (completed / max_time * 100.0).clamp(0.0, 100.0)
                                    } else {
                                        0.0
                                    };
                                    ui.label(format!(
                                        "已代理 {completed:.1} / {max_time:.1} 秒 ({percent:.0}%)"
                                    ))
                                    .on_hover_text(self.buffered_error.as_deref().unwrap_or(
                                        "蓝色底线表示已完成且与当前源文件和预览尺寸匹配的代理片段",
                                    ));
                                    if seek_changed {
                                        self.loaded_preview_seconds = None;
                                        self.preview_change_at = Some(Instant::now());
                                        self.stop_playback();
                                        self.autoplay_pending = false;
                                        self.playback_texture = None;
                                        context.request_repaint_after(Duration::from_millis(150));
                                    }
                                }
                            }
                            if item.media_type == folder::MediaType::Video {
                                ui.horizontal(|ui| {
                                    let label = if self.is_playing {
                                        "暂停 (空格)"
                                    } else {
                                        "播放 (空格)"
                                    };
                                    if button(ui, label).clicked() {
                                        self.toggle_playback(&item, context);
                                    }
                                    ui.label(format!(
                                        "分段代理 {}p · 24 fps",
                                        ProxySize::for_preview_width(self.preview_available_width)
                                            .height
                                    ));
                                });
                                ui.horizontal_wrapped(|ui| {
                                    let ready = self.selected_video_duration().is_some();
                                    if ui
                                        .add_enabled(ready, PressButton::new("标记入点 (I)"))
                                        .clicked()
                                    {
                                        self.mark_video_range(true);
                                    }
                                    if ui
                                        .add_enabled(ready, PressButton::new("标记出点 (O)"))
                                        .clicked()
                                    {
                                        self.mark_video_range(false);
                                    }
                                    ui.label(format!(
                                        "入点 {} → 出点 {}",
                                        self.split_in
                                            .map(|v| format!("{v:.3}s"))
                                            .unwrap_or_else(|| "未标记".into()),
                                        self.split_out
                                            .map(|v| format!("{v:.3}s"))
                                            .unwrap_or_else(|| "未标记".into())
                                    ));
                                    if let Some((start, end)) = self.selected_video_range() {
                                        ui.label(format!("选中 {:.3} 秒", end - start));
                                    }
                                });
                                ui.horizontal_wrapped(|ui| {
                                    if ui
                                        .add_enabled(
                                            self.split_in.is_some(),
                                            PressButton::new("清除入点"),
                                        )
                                        .clicked()
                                    {
                                        self.split_in = None;
                                    }
                                    if ui
                                        .add_enabled(
                                            self.split_out.is_some(),
                                            PressButton::new("清除出点"),
                                        )
                                        .clicked()
                                    {
                                        self.split_out = None;
                                    }
                                    if ui
                                        .add_enabled(
                                            self.split_in.is_some() || self.split_out.is_some(),
                                            PressButton::new("清除范围"),
                                        )
                                        .clicked()
                                    {
                                        self.split_in = None;
                                        self.split_out = None;
                                        self.split_source = None;
                                    }
                                });
                                if self
                                    .split_in
                                    .zip(self.split_out)
                                    .is_some_and(|(start, end)| start >= end)
                                {
                                    ui.colored_label(error_color(ui), "出点必须晚于入点");
                                }
                                if ui
                                    .add_enabled(
                                        self.selected_video_range().is_some()
                                            && self.export_job.is_none(),
                                        PressButton::new("导出选中范围…"),
                                    )
                                    .clicked()
                                {
                                    self.export_selected_range(context);
                                }
                            }
                            ui.add_space(14.0);
                            ui.heading("素材信息");
                            egui::Grid::new("media_details")
                                .num_columns(2)
                                .spacing([24.0, 8.0])
                                .show(ui, |ui| {
                                    ui.label("磁盘文件");
                                    ui.monospace(item.relative_path.display().to_string());
                                    ui.end_row();
                                    ui.label("显示名称");
                                    ui.label(
                                        self.tags
                                            .display_label(&item.relative_path)
                                            .unwrap_or("未设置"),
                                    );
                                    ui.end_row();
                                    ui.label("类型");
                                    ui.label(media_type_label(item.media_type));
                                    ui.end_row();
                                    ui.label("大小");
                                    ui.label(human_size(item.size));
                                    ui.end_row();
                                    ui.label("状态");
                                    ui.colored_label(
                                        status_color(item.status),
                                        item.status.label(),
                                    );
                                    ui.end_row();
                                    if let Some(metadata) = &item.metadata {
                                        ui.label("时长");
                                        ui.label(
                                            metadata
                                                .duration_seconds
                                                .map(format_duration)
                                                .unwrap_or_else(|| "未知".to_string()),
                                        );
                                        ui.end_row();
                                        ui.label("分辨率");
                                        ui.label(match (metadata.width, metadata.height) {
                                            (Some(width), Some(height)) => {
                                                format!("{width} × {height}")
                                            }
                                            _ => "未知".to_string(),
                                        });
                                        ui.end_row();
                                        ui.label("视频编码");
                                        ui.label(metadata.video_codec.as_deref().unwrap_or("未知"));
                                        ui.end_row();
                                        ui.label("音频");
                                        ui.label(if metadata.has_audio {
                                            metadata.audio_codec.as_deref().unwrap_or("有音频")
                                        } else {
                                            "无音频"
                                        });
                                        ui.end_row();
                                        ui.label("拍摄时间（本地）");
                                        ui.label(metadata.capture_time.as_deref().map_or_else(
                                            || "未读取到".to_string(),
                                            |timestamp| {
                                                folder::file_ops::display_capture_time(timestamp)
                                                    .unwrap_or_else(|| {
                                                        format!("{timestamp}（原始值，无有效时区）")
                                                    })
                                            },
                                        ));
                                        ui.end_row();
                                    }
                                    if let Some(error) = &item.probe_error {
                                        ui.label("媒体分析");
                                        ui.colored_label(error_color(ui), error);
                                        ui.end_row();
                                    }
                                });
                            if self.tags.display_label(&item.relative_path).is_some()
                                && ui
                                    .button("清除显示名称")
                                    .on_hover_text("删除 SQLite 中的名称映射，显示原文件名")
                                    .clicked()
                            {
                                let mut next = self.tags.clone();
                                next.display_labels.remove(&item.relative_path);
                                self.commit_tags(next);
                            }
                            let has_automatic_date = item
                                .metadata
                                .as_ref()
                                .and_then(|metadata| metadata.capture_time.as_deref())
                                .and_then(folder::file_ops::media_date_from_capture_time)
                                .or_else(|| {
                                    item.modified
                                        .and_then(folder::file_ops::media_date_from_modified)
                                })
                                .is_some();
                            if !has_automatic_date {
                                ui.horizontal(|ui| {
                                    ui.label("手动日期");
                                    let response = ui.add(
                                        egui::TextEdit::singleline(&mut self.manual_date_input)
                                            .hint_text("YYYYMMDD"),
                                    );
                                    self.text_input_focused |= response.has_focus();
                                    if response.changed() {
                                        let value = self.manual_date_input.trim().to_string();
                                        let mut next = self.tags.clone();
                                        if value.is_empty() {
                                            next.manual_dates.remove(&item.relative_path);
                                            self.commit_tags(next);
                                        } else if folder::file_ops::is_valid_manual_date(&value) {
                                            next.manual_dates
                                                .insert(item.relative_path.clone(), value);
                                            self.commit_tags(next);
                                        }
                                    }
                                });
                                if !self.manual_date_input.trim().is_empty()
                                    && !folder::file_ops::is_valid_manual_date(
                                        self.manual_date_input.trim(),
                                    )
                                {
                                    ui.colored_label(error_color(ui), "请输入有效的 YYYYMMDD 日期");
                                }
                            }
                            ui.add_space(12.0);
                            ui.heading("分类与镜头标记");
                            for (tree, title) in
                                [(TagTree::Category, "分类"), (TagTree::Shot, "镜头类别")]
                            {
                                ui.horizontal(|ui| {
                                    ui.label(format!(
                                        "{title}：{}",
                                        self.tags.path_label(&item.relative_path, tree)
                                    ));
                                    if button(ui, "清除").clicked() {
                                        let mut next = self.tags.clone();
                                        next.clear(&item.relative_path, tree);
                                        self.commit_tags(next);
                                    }
                                });
                                let mut rules: Vec<_> = self
                                    .tags
                                    .rules
                                    .iter()
                                    .filter(|rule| rule.tree == tree)
                                    .cloned()
                                    .collect();
                                rules.sort_by_key(|rule| {
                                    (self.tag_depth(rule.id), rule.order, rule.id)
                                });
                                ui.horizontal_wrapped(|ui| {
                                    for rule in rules {
                                        let label = format!(
                                            "{}{}{}",
                                            "  ".repeat(self.tag_depth(rule.id)),
                                            rule.name,
                                            rule.shortcut
                                                .as_ref()
                                                .map(|key| format!(" [{key}]"))
                                                .unwrap_or_default()
                                        );
                                        if button(ui, label).clicked() {
                                            self.apply_tag(&item.relative_path, rule.id);
                                        }
                                    }
                                });
                            }
                        }
                    } else {
                        ui.vertical_centered(|ui| {
                            ui.add_space(220.0);
                            ui.heading("Folder DIT");
                            ui.label("选择项目文件夹后，素材会显示在左侧列表");
                        });
                    }
                });
        });
    }
}

impl FolderApp {
    fn show_media_row(
        &mut self,
        ui: &mut egui::Ui,
        context: &egui::Context,
        index: usize,
        name: String,
    ) {
        let item = &self.items[index];
        let path = item.absolute_path.clone();
        let media_type = item.media_type;
        let display_name = self
            .tags
            .display_label(&item.relative_path)
            .unwrap_or(&name);
        let marked = self
            .tags
            .marks
            .get(&item.relative_path)
            .is_some_and(|mark| !mark.category.is_empty());
        let abnormal = item.status != folder::MediaStatus::Ready
            || item.probe_error.is_some()
            || (self.selected == Some(index) && self.preview_error.is_some());
        let selected = self.selected == Some(index);
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 78.0), egui::Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                ui.is_enabled(),
                selected,
                display_name,
            )
        });
        let fill = if selected || response.is_pointer_button_down_on() {
            ui.visuals().selection.bg_fill
        } else if response.hovered() {
            ui.visuals().widgets.hovered.weak_bg_fill
        } else {
            egui::Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, 7.0, fill);
        if response.has_focus() {
            ui.painter()
                .rect_stroke(rect, 7.0, ui.visuals().selection.stroke);
        }
        let thumb =
            egui::Rect::from_min_size(rect.min + egui::vec2(8.0, 14.0), egui::vec2(88.0, 50.0));
        ui.painter()
            .rect_filled(thumb, 4.0, egui::Color32::from_rgb(37, 40, 46));
        if let Some(texture) = self.thumbnails.get(&path) {
            let size = texture.size_vec2();
            let scale = (thumb.width() / size.x).min(thumb.height() / size.y);
            let image_rect = egui::Rect::from_center_size(thumb.center(), size * scale);
            ui.painter().image(
                texture.id(),
                image_rect,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        } else {
            ui.painter().text(
                thumb.center(),
                egui::Align2::CENTER_CENTER,
                if self.failed_thumbnails.contains(&path) {
                    "无预览"
                } else {
                    "生成中"
                },
                egui::FontId::proportional(11.0),
                egui::Color32::from_gray(190),
            );
        }
        if media_type == folder::MediaType::Video {
            let pending = self.pending_probes.contains(&path);
            let duration = format_thumbnail_duration(
                item.metadata
                    .as_ref()
                    .and_then(|data| data.duration_seconds),
            )
            .unwrap_or_else(|| if pending { "…" } else { "--:--" }.into());
            draw_thumbnail_duration(ui, thumb, &duration);
        }
        let text_rect = egui::Rect::from_min_max(
            rect.min + egui::vec2(106.0, 8.0),
            rect.max - egui::vec2(8.0, 6.0),
        );
        let mut text_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(text_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        text_ui.spacing_mut().item_spacing.y = 3.0;
        text_ui.add(
            egui::Label::new(egui::RichText::new(display_name).strong().size(13.0)).truncate(),
        );
        text_ui.add(
            egui::Label::new(
                egui::RichText::new(format!("源文件：{name}"))
                    .small()
                    .color(ui::secondary_color(ui)),
            )
            .truncate(),
        );
        let status = format!(
            "{}{}",
            media_type_label(media_type),
            if abnormal {
                " · 异常"
            } else if marked {
                " · 已标记"
            } else {
                " · 未标记"
            }
        );
        let color = if abnormal {
            ui::error_color(ui)
        } else if marked {
            if ui.visuals().dark_mode {
                egui::Color32::from_rgb(131, 205, 157)
            } else {
                egui::Color32::from_rgb(43, 120, 72)
            }
        } else {
            ui::secondary_color(ui)
        };
        text_ui.add(egui::Label::new(egui::RichText::new(status).small().color(color)).truncate());
        let response = response.on_hover_text(format!(
            "显示名称：{}\n磁盘文件：{}\n{}{}",
            self.tags
                .display_label(&item.relative_path)
                .unwrap_or("未设置"),
            item.relative_path.display(),
            item.status.label(),
            item.probe_error
                .as_ref()
                .map(|error| format!("\n{error}"))
                .unwrap_or_default()
        ));
        if rect.intersects(ui.clip_rect())
            && !self.thumbnails.contains_key(&path)
            && !self.pending_thumbnails.contains(&path)
            && !self.failed_thumbnails.contains(&path)
            && self.pending_thumbnails.insert(path.clone())
        {
            let sender = self.worker_sender.clone();
            let context = context.clone();
            thread::spawn(move || {
                let result = load_thumbnail(&path, media_type);
                let _ = sender.send(WorkerResult::Thumbnail(path, result));
                context.request_repaint();
            });
        }
        if selected && self.scroll_to_selected {
            ui.scroll_to_rect(rect, Some(egui::Align::Center));
            self.scroll_to_selected = false;
        }
        if response.clicked() {
            self.selected = Some(index);
            context.request_repaint();
        }
    }

    fn show_media_tree(&mut self, ui: &mut egui::Ui, context: &egui::Context, tree: &MediaTree) {
        let searching = !self.query.trim().is_empty()
            || !self.tag_query.trim().is_empty()
            || !self.date_from_query.trim().is_empty()
            || !self.date_to_query.trim().is_empty();
        for directory in &tree.directories {
            let reveal = self.scroll_to_selected
                && self
                    .selected
                    .and_then(|index| self.items.get(index))
                    .is_some_and(|item| item.relative_path.starts_with(&directory.path));
            let id =
                ui.make_persistent_id(("media-directory", &self.project_root, &directory.path));
            let mut state =
                egui::collapsing_header::CollapsingState::load_with_default_open(context, id, true);
            if searching || reveal {
                state.set_open(true);
            }
            let mut toggle = false;
            let mut header = state.show_header(ui, |ui| {
                toggle = ui
                    .add(
                        ui::PressButton::new(format!(
                            "{} ({})",
                            directory.name,
                            directory.children.file_count()
                        ))
                        .frame(false)
                        .truncate(),
                    )
                    .on_hover_text(directory.path.display().to_string())
                    .clicked();
            });
            if toggle {
                header.toggle();
            }
            header.body(|ui| self.show_media_tree(ui, context, &directory.children));
        }
        for &index in &tree.files {
            let name = self.items[index]
                .relative_path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            self.show_media_row(ui, context, index, name);
        }
    }

    fn load_project_config(&mut self) {
        self.stop_idle_proxy();
        self.clear_buffered_ranges();
        self.stop_playback();
        self.proxy_cache = None;
        self.show_proxy_location = true;
        self.config_error = None;
        let Some(root) = &self.project_root else {
            return;
        };
        match ProjectConfig::migrate_legacy(root) {
            Ok(config) => {
                self.proxy_cache = config
                    .resolved_proxy_directory(root)
                    .map(|directory| Arc::new(ProxyCache::new(directory)));
                self.preferences = config;
                self.show_proxy_location = self.proxy_cache.is_none();
            }
            Err(error) => {
                self.preferences = ProjectConfig::default();
                self.message = format!("项目设置读取失败：{error}");
                self.config_error = Some(error);
            }
        }
    }

    fn set_proxy_location(&mut self, base: PathBuf) {
        let Some(root) = self.project_root.clone() else {
            return;
        };
        if self.config_error.is_some() {
            return;
        }
        let result = (|| -> Result<(), String> {
            let canonical_root = root.canonicalize().map_err(|error| error.to_string())?;
            let canonical_base = base.canonicalize().map_err(|error| error.to_string())?;
            let directory = if canonical_base == canonical_root {
                canonical_root.join(".dit-folder/proxies")
            } else {
                canonical_base.join(".folder-dit-proxies")
            };
            std::fs::create_dir_all(&directory)
                .map_err(|error| format!("无法创建代理目录：{error}"))?;
            let mut config = self.preferences.clone();
            config.proxy.directory = Some(if canonical_base == canonical_root {
                PathBuf::from(".dit-folder/proxies")
            } else {
                directory.clone()
            });
            config.save(&root)?;
            self.stop_idle_proxy();
            self.clear_buffered_ranges();
            self.stop_playback();
            self.preferences = config;
            self.proxy_cache = Some(Arc::new(ProxyCache::new(directory)));
            self.show_proxy_location = false;
            self.loaded_preview_seconds = None;
            self.autoplay_pending = self.preferences.autoplay
                && self
                    .selected
                    .and_then(|index| self.items.get(index))
                    .is_some_and(|item| item.media_type == folder::MediaType::Video);
            self.message = "代理位置已保存到 .dit-folder/config.json".into();
            Ok(())
        })();
        if let Err(error) = result {
            self.message = error;
        }
    }

    fn proxy_location_dialog(&mut self, context: &egui::Context) {
        if !self.show_proxy_location {
            return;
        }
        let Some(root) = self.project_root.clone() else {
            return;
        };
        let mut choice = None;
        let mut reload = false;
        let mut open = true;
        egui::Window::new("代理缓存位置")
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(context, |ui| {
                if let Some(error) = &self.config_error {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        format!("项目 config.json 无法读取：{error}"),
                    );
                    ui.label("请修复配置文件后重新读取，原文件不会被覆盖。");
                    reload = ui::button(ui, "重新读取配置").clicked();
                    return;
                }
                ui.label("此项目的预览代理保存在什么位置？");
                ui.label("按需生成短片段；可启用闲时准备。设置保存在项目内的 .dit-folder/config.json。");
                if let Some(directory) = self.preferences.resolved_proxy_directory(&root) {
                    ui.label(format!("当前：{}", directory.display()));
                }
                ui.add_space(8.0);
                if ui
                    .button("项目文件夹内")
                    .on_hover_text(root.join(".dit-folder/proxies").display().to_string())
                    .clicked()
                {
                    choice = Some(root.clone());
                }
                if ui::button(ui, "选择其他位置…").clicked() {
                    choice = rfd::FileDialog::new()
                        .set_title("选择代理缓存的存储位置")
                        .pick_folder();
                }
                ui.label("项目内缓存放在 .dit-folder/proxies；外部位置使用 .folder-dit-proxies 子文件夹。");
                ui.label("更换位置不会移动或删除旧缓存。");
            });
        if reload {
            self.load_project_config();
        } else if let Some(base) = choice {
            self.set_proxy_location(base);
        } else if !open {
            self.show_proxy_location = false;
            self.loaded_preview_seconds = None;
        }
    }

    fn toggle_playback(&mut self, item: &folder::MediaItem, context: &egui::Context) {
        self.pause_idle_proxy();
        self.autoplay_pending = false;
        if self.is_playing {
            if let Some(playback) = &self.playback {
                playback.control.pause();
                while playback.receiver.try_recv().is_ok() {}
            }
            self.is_playing = false;
        } else if let Some(playback) = &self.playback {
            while playback.receiver.try_recv().is_ok() {}
            playback.control.resume();
            self.is_playing = true;
        } else {
            self.start_playback(
                item.absolute_path.clone(),
                item.metadata.as_ref().is_none_or(|data| data.has_audio),
                context,
            );
        }
        context.request_repaint();
    }

    fn step_video_frame(&mut self, forward: bool, context: &egui::Context) {
        if self.is_playing {
            return;
        }
        let Some(duration) = self.selected_video_duration() else {
            return;
        };
        let Some(seconds) = stepped_preview_seconds(self.preview_seconds, duration, forward) else {
            return;
        };
        if seconds == self.preview_seconds {
            return;
        }
        self.stop_playback();
        self.preview_seconds = seconds;
        self.loaded_preview_seconds = None;
        self.preview_change_at = None;
        self.autoplay_pending = false;
        self.playback_texture = None;
        context.request_repaint();
    }

    fn choose_project_folder(&mut self, context: &egui::Context) {
        self.pause_idle_proxy();
        let Some(path) = rfd::FileDialog::new()
            .set_title("选择 Folder DIT 项目文件夹")
            .pick_folder()
        else {
            return;
        };
        self.stop_selected_proxy();
        self.stop_idle_proxy();
        self.clear_buffered_ranges();
        self.project_input = path.display().to_string();
        self.project_root = Some(path);
        self.selected = None;
        self.load_tags();
        self.load_project_config();
        self.register_project();
        self.scan_current_project(context);
    }

    fn register_project(&mut self) {
        let Some(root) = &self.project_root else {
            return;
        };
        match AppConfig::default_path()
            .and_then(ProjectRegistry::load)
            .and_then(|mut registry| {
                registry.register(root)?;
                registry.save()
            }) {
            Ok(()) => self.message = "项目已注册".to_string(),
            Err(error) => self.message = format!("项目配置失败：{error}"),
        }
    }

    fn scan_current_project(&mut self, context: &egui::Context) {
        let Some(root) = self.project_root.clone() else {
            self.message = "请先选择项目文件夹".to_string();
            return;
        };
        self.stop_selected_proxy();
        self.stop_idle_proxy();
        self.clear_buffered_ranges();
        self.scanning = true;
        self.scan_generation = self.scan_generation.wrapping_add(1);
        let generation = self.scan_generation;
        self.message = "正在扫描项目文件夹并读取文件指纹…".to_string();
        let sender = self.worker_sender.clone();
        let context = context.clone();
        thread::spawn(move || {
            let mut options = ScanOptions::default();
            options.probe_video = false;
            options.include_unknown = false;
            let result = MediaScanner::new(options).scan(&root).map(|report| {
                let identities = scan_media_identities(&report.items);
                (report, identities)
            });
            let _ = sender.send(WorkerResult::Scan(generation, root, result));
            context.request_repaint();
        });
    }

    fn handle_keyboard(&mut self, context: &egui::Context) {
        let timeline_focused = self
            .timeline_slider_id
            .is_some_and(|id| context.memory(|memory| memory.has_focus(id)));
        if self.text_input_focused
            || self.show_rules
            || self.show_proxy_location
            || self.show_organize_plan
            || context.memory(|memory| memory.any_popup_open())
            // A pointer press may open a menu or focus text later in this frame.
            // Let that action own the input before handling media shortcuts.
            || context.input(|input| input.pointer.any_pressed())
        {
            return;
        }
        if let Some(item) = self
            .selected
            .and_then(|index| self.items.get(index))
            .filter(|item| item.media_type == folder::MediaType::Video)
            .cloned()
        {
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
                    {
                        if modifiers.is_none() {
                            toggle |= !repeat;
                            return false;
                        }
                    }
                    true
                });
            });
            if toggle {
                self.toggle_playback(&item, context);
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
                    {
                        if modifiers.is_none() {
                            steps.push(*key == egui::Key::ArrowRight);
                            return false;
                        }
                    }
                    true
                });
            });
            for forward in steps {
                self.step_video_frame(forward, context);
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
        for shortcut in shortcuts {
            match shortcut.as_str() {
                "I" | "O" if self.selected_video_duration().is_some() => {
                    self.mark_video_range(shortcut == "I");
                    return;
                }
                _ if timeline_focused => return,
                "R" => {
                    self.rename_selected();
                    return;
                }
                "D" => {
                    self.delete_selected();
                    return;
                }
                _ => {}
            }
            if let Some(id) = self.tags.shortcut_target(&shortcut) {
                if self.project_root.is_none() || self.tag_path.is_none() {
                    self.message = "请先打开项目，再使用标记快捷键".into();
                    return;
                }
                let Some(path) = self
                    .selected
                    .and_then(|index| self.items.get(index))
                    .map(|item| item.relative_path.clone())
                else {
                    self.message = "请先选择一个素材，再使用标记快捷键".into();
                    return;
                };
                self.apply_tag(&path, id);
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
        let matching = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| self.item_matches_search(item));
        let visible: Vec<usize> = if self.preferences.file_view == FileView::Tree {
            MediaTree::from_paths(
                matching.map(|(index, item)| (index, item.relative_path.as_path())),
            )
            .file_indices()
        } else {
            matching.map(|(index, _)| index).collect()
        };
        if visible.is_empty() {
            return;
        }
        let current = self
            .selected
            .and_then(|selected| visible.iter().position(|index| *index == selected));
        if next {
            self.selected =
                Some(visible[current.map_or(0, |position| (position + 1) % visible.len())]);
        } else if previous {
            self.selected = Some(
                visible[current.map_or(visible.len() - 1, |position| {
                    (position + visible.len() - 1) % visible.len()
                })],
            );
        }
        self.scroll_to_selected = true;
        context.request_repaint();
    }

    fn poll_workers(&mut self, context: &egui::Context) {
        while let Ok(result) = self.worker_receiver.try_recv() {
            match result {
                WorkerResult::Scan(generation, root, result)
                    if generation == self.scan_generation
                        && self.project_root.as_ref() == Some(&root) =>
                {
                    self.scanning = false;
                    match result {
                        Ok((report, identities)) => {
                            let mut next = self.tags.clone();
                            let identity_report =
                                reconcile_media_identities(&mut next, &identities);
                            let identity_saved = if self.tag_path.is_some() {
                                !identity_report.changed || self.commit_tags(next)
                            } else {
                                self.message = self
                                    .tag_load_error
                                    .clone()
                                    .unwrap_or_else(|| "项目数据库不可用".into());
                                false
                            };
                            let identity_error = (!identity_saved).then(|| self.message.clone());
                            self.stop_playback();
                            self.items = report.items;
                            self.pending_probes.clear();
                            self.thumbnails.clear();
                            self.pending_thumbnails.clear();
                            self.failed_thumbnails.clear();
                            let probe_paths: Vec<PathBuf> = self
                                .items
                                .iter()
                                .filter(|item| item.media_type == folder::MediaType::Video)
                                .map(|item| item.absolute_path.clone())
                                .collect();
                            let image_paths: Vec<PathBuf> = self
                                .items
                                .iter()
                                .filter(|item| item.media_type == folder::MediaType::Image)
                                .map(|item| item.absolute_path.clone())
                                .collect();
                            self.pending_probes.extend(probe_paths.iter().cloned());
                            let sender = self.worker_sender.clone();
                            let context = context.clone();
                            thread::spawn(move || {
                                for path in probe_paths {
                                    let result = folder::probe_media(&path);
                                    if sender.send(WorkerResult::Probe(path, result)).is_err() {
                                        break;
                                    }
                                    context.request_repaint();
                                }
                                for path in image_paths {
                                    let result = image::image_dimensions(&path)
                                        .map(|_| ())
                                        .map_err(|error| error.to_string());
                                    if sender
                                        .send(WorkerResult::ImageValidation(path, result))
                                        .is_err()
                                    {
                                        break;
                                    }
                                    context.request_repaint();
                                }
                            });
                            self.selected = self.items.first().map(|_| 0);
                            self.preview_path = None;
                            self.preview_request = None;
                            self.preview_texture = None;
                            self.playback_texture = None;
                            self.preview_seconds = 0.0;
                            self.split_in = None;
                            self.split_out = None;
                            self.split_source = None;
                            self.selected_at = None;
                            self.message = format!("扫描完成：{} 个素材", self.items.len());
                            if identity_report.relocated > 0 && identity_saved {
                                self.message.push_str(&format!(
                                    "；已识别 {} 个移动文件",
                                    identity_report.relocated
                                ));
                            }
                            if let Some(error) = identity_error {
                                self.message.push_str(&format!("；{error}"));
                            }
                            let warnings: Vec<_> = report
                                .warnings
                                .into_iter()
                                .chain(identity_report.messages)
                                .collect();
                            if let Some(first) = warnings.first() {
                                self.message.push_str(&format!(
                                    "；{} 条提示：{}",
                                    warnings.len(),
                                    first
                                ));
                            }
                        }
                        Err(error) => self.message = format!("扫描失败：{error}"),
                    }
                }
                WorkerResult::VideoExport(destination, result) => {
                    if let Some(job) = self.export_job.take() {
                        let _ = job.worker.join();
                    }
                    self.message = match result {
                        Ok(()) => {
                            format!("已导出选中范围：{}（原视频未修改）", destination.display())
                        }
                        Err(error) => format!("视频导出：{error}"),
                    };
                }
                WorkerResult::Probe(path, result) => {
                    self.pending_probes.remove(&path);
                    if let Some(item) = self
                        .items
                        .iter_mut()
                        .find(|item| item.absolute_path == path)
                    {
                        match result {
                            Ok(metadata) => item.metadata = Some(metadata),
                            Err(error) => item.probe_error = Some(error.to_string()),
                        }
                    }
                }
                WorkerResult::ImageValidation(path, result) => {
                    if let Some(item) = self
                        .items
                        .iter_mut()
                        .find(|item| item.absolute_path == path)
                    {
                        if let Err(error) = result {
                            item.probe_error = Some(format!("图片无法读取：{error}"));
                        }
                    }
                }
                WorkerResult::Thumbnail(path, result) => {
                    self.pending_thumbnails.remove(&path);
                    match result {
                        Ok(image) => {
                            let texture = context.load_texture(
                                format!("thumbnail:{}", path.display()),
                                image,
                                egui::TextureOptions::LINEAR,
                            );
                            self.thumbnails.insert(path, texture);
                        }
                        Err(_) => {
                            self.failed_thumbnails.insert(path);
                        }
                    }
                }
                WorkerResult::Preview(generation, path, position, result) => {
                    if generation == self.preview_generation
                        && self.preview_request.as_ref() == Some(&(path.clone(), position))
                    {
                        self.preview_request = None;
                        self.preview_control = None;
                        let current_position = (self.preview_seconds * 1000.0) as u64;
                        if !self.is_playing
                            && self.preview_path.as_ref() == Some(&path)
                            && current_position == position
                        {
                            let mut loaded_position = position;
                            match result {
                                Ok((image, actual_seconds)) => {
                                    self.preview_texture = Some(context.load_texture(
                                        "selected-preview",
                                        image,
                                        egui::TextureOptions::LINEAR,
                                    ));
                                    self.playback_texture = None;
                                    self.preview_error = None;
                                    if let Some(seconds) = actual_seconds {
                                        self.preview_seconds = seconds;
                                        loaded_position = (seconds * 1000.0) as u64;
                                    }
                                }
                                Err(error) => self.preview_error = Some(error),
                            }
                            self.loaded_preview_seconds = Some(loaded_position as f64 / 1000.0);
                        }
                    }
                }
                WorkerResult::ProxyRanges(generation, source, revision, result) => {
                    if generation == self.buffered_generation
                        && self.buffered_request == Some((generation, revision))
                        && !self.scanning
                        && self.buffered_scope_matches(&source)
                    {
                        self.buffered_request = None;
                        self.buffered_revision = Some(revision);
                        match result {
                            Ok(ranges) => {
                                self.buffered_ranges = ranges;
                                self.buffered_error = None;
                            }
                            Err(error) => {
                                self.buffered_ranges.clear();
                                self.buffered_error = Some(error);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn update_preview(&mut self, context: &egui::Context) {
        let Some(item) = self
            .selected
            .and_then(|index| self.items.get(index))
            .cloned()
        else {
            self.stop_playback();
            self.preview_path = None;
            self.preview_texture = None;
            self.preview_proxy_size = None;
            return;
        };
        let path = item.absolute_path.clone();
        if self.preview_path.as_ref() != Some(&path) {
            self.stop_playback();
            self.preview_path = Some(path.clone());
            self.manual_date_input = self
                .tags
                .manual_dates
                .get(&item.relative_path)
                .cloned()
                .unwrap_or_default();
            self.preview_texture = None;
            self.playback_texture = None;
            self.preview_request = None;
            self.preview_error = None;
            self.preview_seconds = 0.0;
            self.split_in = None;
            self.split_out = None;
            self.split_source = None;
            self.loaded_preview_seconds = None;
            self.preview_proxy_size = None;
            self.preview_change_at = None;
            self.selected_at = Some(Instant::now());
            self.autoplay_pending =
                item.media_type == folder::MediaType::Video && self.preferences.autoplay;
        }
        if item.media_type == folder::MediaType::Video
            && (self.proxy_cache.is_none() || self.show_proxy_location)
        {
            return;
        }
        let proxy_size = ProxySize::for_preview_width(self.preview_available_width);
        if item.media_type == folder::MediaType::Video {
            if self
                .preview_proxy_size
                .is_some_and(|previous| previous != proxy_size)
            {
                let resume_playback = self.is_playing;
                self.stop_playback();
                self.loaded_preview_seconds = None;
                self.preview_error = None;
                self.autoplay_pending |= resume_playback;
            }
            self.preview_proxy_size = Some(proxy_size);
        }
        if self.autoplay_pending && item.media_type == folder::MediaType::Video {
            self.autoplay_pending = false;
            self.start_playback(
                path.clone(),
                item.metadata.as_ref().is_none_or(|data| data.has_audio),
                context,
            );
        }
        if item.media_type == folder::MediaType::Video
            && item.metadata.is_none()
            && item.probe_error.is_none()
            && self
                .selected_at
                .is_some_and(|at| at.elapsed() >= Duration::from_millis(200))
            && self.pending_probes.insert(path.clone())
        {
            let sender = self.worker_sender.clone();
            let context = context.clone();
            let probe_path = path.clone();
            thread::spawn(move || {
                let result = folder::probe_media(&probe_path);
                let _ = sender.send(WorkerResult::Probe(probe_path, result));
                context.request_repaint();
            });
        }
        if item.media_type == folder::MediaType::Video
            && item.metadata.is_none()
            && item.probe_error.is_none()
            && self
                .selected_at
                .is_some_and(|at| at.elapsed() < Duration::from_millis(200))
        {
            context.request_repaint_after(Duration::from_millis(200));
        }
        if self.playback.is_some() || item.media_type == folder::MediaType::Unknown {
            return;
        }
        if let Some(changed_at) = self.preview_change_at {
            if changed_at.elapsed() < Duration::from_millis(150) {
                context.request_repaint_after(Duration::from_millis(150));
                return;
            }
            self.preview_change_at = None;
        }
        let position = if item.media_type == folder::MediaType::Video {
            (self.preview_seconds * 1000.0) as u64
        } else {
            0
        };
        if self.preview_request.as_ref() == Some(&(path.clone(), position))
            || self.loaded_preview_seconds == Some(position as f64 / 1000.0)
        {
            return;
        }
        if let Some(control) = self.preview_control.take() {
            control.stop();
        }
        self.stop_selected_proxy();
        let cache = self.proxy_cache.clone();
        self.pause_idle_proxy();
        let control = Arc::new(PlaybackControl::default());
        self.preview_control = Some(Arc::clone(&control));
        self.preview_generation = self.preview_generation.wrapping_add(1);
        let generation = self.preview_generation;
        self.preview_request = Some((path.clone(), position));
        self.preview_error = None;
        let sender = self.worker_sender.clone();
        let context = context.clone();
        thread::spawn(move || {
            let result = load_preview_image(
                &path,
                item.media_type,
                position as f64 / 1000.0,
                &control,
                cache.as_deref(),
                proxy_size,
            );
            if !control.stop.load(Ordering::Relaxed) {
                let _ = sender.send(WorkerResult::Preview(generation, path, position, result));
                context.request_repaint();
            }
        });
    }

    fn start_playback(&mut self, path: PathBuf, has_audio: bool, context: &egui::Context) {
        self.pause_idle_proxy();
        let Some(cache) = self.proxy_cache.clone() else {
            self.show_proxy_location = true;
            return;
        };
        let proxy_size = ProxySize::for_preview_width(self.preview_available_width);
        let position = (self.preview_seconds * 1000.0) as u64;
        let keep_preparation = self.preview_request.as_ref() == Some(&(path.clone(), position))
            && self.preview_proxy_size == Some(proxy_size)
            && self
                .preview_control
                .as_ref()
                .is_some_and(|control| !control.stop.load(Ordering::Relaxed));
        if keep_preparation {
            // The playback worker waits on the cache's chunk lock and reuses
            // this encode. Preserve its control and generation until completion
            // so later stop/seek/selection changes can still cancel it.
            if let Some(playback) = self.playback.take() {
                playback.control.stop();
            }
        } else {
            // Starting playback reuses the selected video's background fill.
            // Explicit seek/selection/stop paths still cancel both kinds of work.
            self.stop_foreground_playback();
        }
        self.preview_proxy_size = Some(proxy_size);
        self.preview_error = None;
        let control = Arc::new(PlaybackControl::default());
        let thread_control = Arc::clone(&control);
        let (sender, receiver) = mpsc::sync_channel(2);
        let offset_seconds = self.preview_seconds;
        let worker_path = path.clone();
        let worker_context = context.clone();
        thread::spawn(move || {
            run_proxy_decoder(
                worker_path,
                offset_seconds,
                has_audio,
                proxy_size,
                thread_control,
                sender,
                worker_context,
                cache,
            )
        });
        self.playback = Some(PlaybackState { control, receiver });
        self.is_playing = true;
    }

    fn stop_playback(&mut self) {
        self.stop_selected_proxy();
        self.stop_foreground_playback();
    }

    fn stop_foreground_playback(&mut self) {
        self.preview_generation = self.preview_generation.wrapping_add(1);
        if let Some(control) = self.preview_control.take() {
            control.stop();
        }
        self.preview_request = None;
        if let Some(playback) = self.playback.take() {
            playback.control.stop();
        }
        self.is_playing = false;
    }

    fn poll_playback(&mut self, context: &egui::Context) {
        let Some(playback) = &self.playback else {
            return;
        };
        let mut latest = None;
        let mut disconnected = false;
        loop {
            match playback.receiver.try_recv() {
                Ok(PlaybackEvent::Frame(frame)) if self.is_playing => latest = Some(frame),
                Ok(PlaybackEvent::Frame(_)) => {}
                Ok(PlaybackEvent::Error(error)) => {
                    self.preview_error = Some(error);
                    self.preview_texture = None;
                    self.playback_texture = None;
                    latest = None;
                    disconnected = true;
                }
                Ok(PlaybackEvent::Warning(message)) => self.message = message,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if let Some(frame) = latest {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [frame.size.width, frame.size.height],
                &frame.rgba,
            );
            if let Some(texture) = &mut self.playback_texture {
                texture.set(image, egui::TextureOptions::LINEAR);
            } else {
                self.playback_texture = Some(context.load_texture(
                    "proxy-playback",
                    image,
                    egui::TextureOptions::LINEAR,
                ));
            }
            self.preview_seconds = frame.seconds;
        }
        if disconnected {
            self.playback = None;
            self.is_playing = false;
            self.loaded_preview_seconds =
                Some((self.preview_seconds * 1000.0) as u64 as f64 / 1000.0);
        }
    }
}

fn buffered_seconds(ranges: &[(f64, f64)], duration: Option<f64>) -> f64 {
    let limit = duration.filter(|duration| duration.is_finite() && *duration >= 0.0);
    ranges
        .iter()
        .filter(|(start, end)| start.is_finite() && end.is_finite())
        .map(|(start, end)| {
            let end = limit.map_or(*end, |duration| end.min(duration));
            (end - start.max(0.0)).max(0.0)
        })
        .fold(0.0, |total, seconds| total + seconds)
}

#[cfg(test)]
mod idle_proxy_ui_tests {
    use super::*;

    fn app_with_range_request() -> FolderApp {
        let mut app = FolderApp::default();
        app.items.push(folder::MediaItem {
            relative_path: PathBuf::from("clip.mp4"),
            absolute_path: PathBuf::from("/project/clip.mp4"),
            media_type: folder::MediaType::Video,
            status: folder::MediaStatus::Ready,
            size: 100,
            modified: Some(SystemTime::UNIX_EPOCH),
            metadata: None,
            probe_error: None,
        });
        app.selected = Some(0);
        app.proxy_cache = Some(Arc::new(ProxyCache::new(PathBuf::from("/cache"))));
        app.buffered_source = app.selected_proxy_source();
        app.buffered_cache = app.proxy_cache.clone();
        app.buffered_generation = 4;
        app.buffered_request = Some((4, 0));
        app
    }

    fn queue_ranges(app: &FolderApp, ranges: Vec<(f64, f64)>) {
        app.worker_sender
            .send(WorkerResult::ProxyRanges(
                app.buffered_generation,
                app.buffered_source.clone().unwrap(),
                0,
                Ok(ranges),
            ))
            .unwrap();
    }

    #[test]
    fn completed_proxy_ranges_update_selected_video_and_clip_last_chunk() {
        assert_eq!(format!("{:.1}", buffered_seconds(&[], Some(9.0))), "0.0");
        let mut app = app_with_range_request();
        queue_ranges(&app, vec![(0.0, 2.0), (4.0, 6.0), (8.0, 9.1)]);
        app.poll_workers(&egui::Context::default());
        assert_eq!(app.buffered_ranges, [(0.0, 2.0), (4.0, 6.0), (8.0, 9.1)]);
        assert_eq!(buffered_seconds(&app.buffered_ranges, Some(9.0)), 5.0);
        assert_eq!(app.buffered_revision, Some(0));
        assert!(app.buffered_request.is_none());
    }

    #[test]
    fn stale_proxy_ranges_cannot_cross_selection_source_resolution_cache_or_generation() {
        for change in 0..7 {
            let mut app = app_with_range_request();
            queue_ranges(&app, vec![(0.0, 2.0)]);
            match change {
                0 => app.selected = None,
                1 => app.items[0].absolute_path = PathBuf::from("/project/other.mp4"),
                2 => app.items[0].size += 1,
                3 => app.items[0].modified = None,
                4 => app.preview_available_width = 640.0,
                5 => app.proxy_cache = Some(Arc::new(ProxyCache::new(PathBuf::from("/cache")))),
                6 => app.buffered_generation += 1,
                _ => unreachable!(),
            }
            app.poll_workers(&egui::Context::default());
            assert!(
                app.buffered_ranges.is_empty(),
                "accepted stale range case {change}"
            );
            assert_eq!(app.buffered_revision, None);
        }
    }

    #[test]
    fn disabling_idle_render_stops_worker_and_reenabling_rebuilds_current_scope() {
        let mut app = app_with_range_request();
        let root = std::env::temp_dir().join(format!(
            "folder-idle-ui-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        std::fs::create_dir_all(&root).unwrap();
        app.project_root = Some(root.clone());
        // The scheduler must remain foreground-blocked: this is a lifecycle
        // test and must not encode fixtures or inspect the user's media.
        app.is_playing = true;
        let context = egui::Context::default();
        app.update_idle_proxy(&context);
        assert!(app.idle_proxy.is_some());
        assert_eq!(
            app.idle_proxy.as_ref().unwrap().status(),
            IdleProxyStatus::Waiting
        );
        app.set_idle_proxy_enabled(false);
        app.update_idle_proxy(&context);
        assert!(app.idle_proxy.is_none());
        assert!(!ProjectConfig::load(&root).unwrap().proxy.idle_render);
        app.preview_available_width = 640.0;
        app.set_idle_proxy_enabled(true);
        app.update_idle_proxy(&context);
        assert!(app.idle_proxy.is_some());
        assert_eq!(app.idle_proxy_scope.as_ref().unwrap().size.height, 360);
        assert!(ProjectConfig::load(&root).unwrap().proxy.idle_render);
        app.scanning = true;
        app.update_idle_proxy(&context);
        assert!(app.idle_proxy.is_none());
        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn selected_buffer_tracks_source_cache_and_size_but_not_natural_playhead_progress() {
        let mut app = app_with_range_request();
        let context = egui::Context::default();
        app.preview_path = Some(app.items[0].absolute_path.clone());
        app.preview_proxy_size = Some(ProxySize::for_preview_width(app.preview_available_width));
        // Keep the fake source's worker waiting; no filesystem work belongs in
        // this scope/lifecycle test.
        app.preview_request = Some((app.items[0].absolute_path.clone(), 0));
        app.update_selected_proxy(&context);
        assert_eq!(app.selected_proxy_scope.as_ref().unwrap().start_chunk, 0);
        app.preview_seconds = 5.0;
        app.is_playing = true;
        app.update_selected_proxy(&context);
        assert_eq!(app.selected_proxy_scope.as_ref().unwrap().start_chunk, 0);
        app.items[0].size += 1;
        app.update_selected_proxy(&context);
        assert_eq!(app.selected_proxy_scope.as_ref().unwrap().start_chunk, 2);
        assert_eq!(
            app.selected_proxy_scope
                .as_ref()
                .unwrap()
                .source
                .source
                .bytes,
            101
        );
        app.proxy_cache = Some(Arc::new(ProxyCache::new(PathBuf::from("/new-cache"))));
        app.update_selected_proxy(&context);
        assert!(Arc::ptr_eq(
            &app.selected_proxy_scope.as_ref().unwrap().cache,
            app.proxy_cache.as_ref().unwrap()
        ));
        app.preview_available_width = 640.0;
        app.update_selected_proxy(&context);
        assert!(
            app.selected_proxy.is_none(),
            "wait until the resized foreground preview is installed"
        );
        app.preview_proxy_size = Some(ProxySize::for_preview_width(640.0));
        app.update_selected_proxy(&context);
        assert_eq!(
            app.selected_proxy_scope
                .as_ref()
                .unwrap()
                .source
                .size
                .height,
            360
        );
        app.selected = None;
        app.update_selected_proxy(&context);
        assert!(app.selected_proxy.is_none());
    }
}

impl Drop for FolderApp {
    fn drop(&mut self) {
        self.stop_idle_proxy();
        self.stop_playback();
        if let Some(job) = self.export_job.take() {
            job.cancel.store(true, Ordering::Relaxed);
            let _ = job.worker.join();
        }
        if let Some(path) = &self.tag_path {
            if let Err(error) = self.tags.save_sqlite(path) {
                eprintln!("退出前保存项目数据库失败：{error}");
            }
        }
    }
}

fn empty_rule(tree: TagTree, parent: Option<u64>) -> TagRule {
    TagRule {
        id: 0,
        tree,
        parent,
        name: String::new(),
        shortcut: None,
        order: 0,
        ignore_short_media: None,
    }
}

fn safe_filename_component(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .map(|character| {
            if character.is_control()
                || matches!(
                    character,
                    '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
                )
            {
                '_'
            } else {
                character
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.');
    if cleaned.is_empty() {
        "未命名".into()
    } else {
        cleaned.to_string()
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

fn seek_frame(seconds: f64) -> Result<(u64, u64), String> {
    if !seconds.is_finite() || seconds < 0.0 || seconds > u32::MAX as f64 {
        return Err("预览时间无效".into());
    }
    let frame = (seconds * PROXY_FPS - 1e-7).ceil().max(0.0) as u64;
    Ok((frame / CHUNK_FRAMES, frame % CHUNK_FRAMES))
}

fn stepped_preview_seconds(seconds: f64, duration: f64, forward: bool) -> Option<f64> {
    if !seconds.is_finite()
        || !duration.is_finite()
        || duration <= 0.0
        || duration > u32::MAX as f64
    {
        return None;
    }
    // Still previews round upward to a proxy frame and clamp at the final
    // frame. Step from that displayed frame, including after arbitrary seeks.
    let last = ((duration * PROXY_FPS - 1e-7).ceil() - 1.0).max(0.0) as u64;
    let current = ((seconds.max(0.0) * PROXY_FPS - 1e-7).ceil().max(0.0) as u64).min(last);
    let next = if forward {
        current.saturating_add(1).min(last)
    } else {
        current.saturating_sub(1)
    };
    Some(next as f64 / PROXY_FPS)
}

fn finish_process(slot: &Mutex<Option<std::process::Child>>, kill: bool) -> Result<(), String> {
    let child = slot.lock().map_err(|_| "播放进程锁不可用")?.take();
    if let Some(mut child) = child {
        if kill {
            let _ = child.kill();
        }
        let status = child
            .wait()
            .map_err(|error| format!("无法回收播放进程：{error}"))?;
        if !kill && !status.success() {
            return Err(format!("代理解码失败：{status}"));
        }
    }
    Ok(())
}

fn spawn_cached_decoder(
    chunk: &ProxyChunk,
    control: &PlaybackControl,
) -> Result<std::process::ChildStdout, String> {
    let executable = env::var_os("FOLDER_FFMPEG").unwrap_or_else(|| "ffmpeg".into());
    let mut child = std::process::Command::new(executable)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-threads",
            "2",
            "-i",
        ])
        .arg(&chunk.path)
        .args([
            "-map",
            "0:v:0",
            "-an",
            "-sn",
            "-dn",
            "-fps_mode",
            "passthrough",
            "-threads",
            "2",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|error| format!("无法启动代理解码：{error}"))?;
    let stdout = child.stdout.take().ok_or("无法读取代理帧")?;
    let mut slot = control.process.lock().map_err(|_| "播放进程锁不可用")?;
    if control.stop.load(Ordering::Relaxed) {
        let _ = child.kill();
        let _ = child.wait();
        return Err("播放已取消".into());
    }
    *slot = Some(child);
    Ok(stdout)
}

impl PlaybackControl {
    fn wait_for_frame(&self, deadline: &mut Instant) -> bool {
        let Ok(mut paused) = self.paused.lock() else {
            return false;
        };
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return false;
            }
            if *paused {
                let Ok(guard) = self.wake.wait(paused) else {
                    return false;
                };
                paused = guard;
                *deadline = Instant::now();
            } else {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return true;
                }
                let Ok((guard, _)) = self.wake.wait_timeout(paused, remaining) else {
                    return false;
                };
                paused = guard;
            }
        }
    }

    fn start_audio(&self, path: &std::path::Path, seconds: f64) -> Result<(), String> {
        let paused = self.paused.lock().map_err(|_| "播放状态不可用")?;
        if *paused || self.stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let mut audio = self.audio.lock().map_err(|_| "音频进程锁不可用")?;
        if audio.is_some() {
            return Ok(());
        }
        let executable = env::var_os("FOLDER_FFPLAY").unwrap_or_else(|| "ffplay".into());
        *audio = Some(
            std::process::Command::new(executable)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-nodisp",
                    "-autoexit",
                    "-vn",
                    "-ss",
                ])
                .arg(format!("{seconds:.9}"))
                .arg(path)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|error| format!("音频无法播放：{error}"))?,
        );
        Ok(())
    }
}

fn run_proxy_decoder(
    path: PathBuf,
    offset_seconds: f64,
    has_audio: bool,
    proxy_size: ProxySize,
    control: Arc<PlaybackControl>,
    sender: SyncSender<PlaybackEvent>,
    context: egui::Context,
    cache: Arc<ProxyCache>,
) {
    let mut prefetch: Option<thread::JoinHandle<Result<Option<ProxyChunk>, String>>> = None;
    let result = (|| -> Result<(), String> {
        let (mut index, mut skip) = seek_frame(offset_seconds)?;
        let frame_interval = Duration::from_secs_f64(1.0 / PROXY_FPS);
        let mut audio_enabled = has_audio;
        let mut deadline = Instant::now();
        loop {
            if !control.wait_until_playing() {
                return Ok(());
            }
            let chunk = if let Some(worker) = prefetch.take() {
                if !worker.is_finished() {
                    control.stop_audio();
                }
                worker.join().map_err(|_| "代理生成线程异常退出")??
            } else {
                cache.ensure_chunk(&path, index, proxy_size, &control.stop, &control.encoder)?
            };
            let Some(chunk) = chunk else {
                return Ok(());
            };
            if !control.wait_until_playing() {
                return Ok(());
            }
            // The next chunk is the only speculative work, even for very long clips.
            let full_chunk = chunk.frame_count == CHUNK_FRAMES;
            if full_chunk {
                let cache = Arc::clone(&cache);
                let control = Arc::clone(&control);
                let path = path.clone();
                prefetch = Some(thread::spawn(move || {
                    if !control.wait_until_playing() {
                        return Ok(None);
                    }
                    cache.ensure_chunk(
                        &path,
                        index + 1,
                        proxy_size,
                        &control.stop,
                        &control.encoder,
                    )
                }));
            }
            let mut stdout = spawn_cached_decoder(&chunk, &control)?;
            for frame_index in 0..chunk.frame_count {
                if control.stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let mut rgba = vec![0; proxy_size.width * proxy_size.height * 4];
                stdout
                    .read_exact(&mut rgba)
                    .map_err(|error| format!("无法读取代理帧：{error}"))?;
                if frame_index < skip {
                    continue;
                }
                // A cold chunk or a slow decoder can stall. Rebase video and audio together.
                if Instant::now().saturating_duration_since(deadline) > frame_interval {
                    control.stop_audio();
                    deadline = Instant::now();
                }
                if !control.wait_for_frame(&mut deadline) {
                    return Ok(());
                }
                let seconds = chunk.start_seconds + frame_index as f64 / PROXY_FPS;
                match sender.try_send(PlaybackEvent::Frame(PlaybackFrame {
                    rgba,
                    seconds,
                    size: proxy_size,
                })) {
                    Ok(()) => {
                        if audio_enabled {
                            if let Err(error) = control.start_audio(&path, seconds) {
                                audio_enabled = false;
                                let _ = sender.try_send(PlaybackEvent::Warning(error));
                            }
                        }
                        context.request_repaint();
                    }
                    Err(mpsc::TrySendError::Full(_)) => {}
                    Err(mpsc::TrySendError::Disconnected(_)) => return Ok(()),
                }
                deadline += frame_interval;
            }
            drop(stdout);
            finish_process(&control.process, false)?;
            if !full_chunk {
                return Ok(());
            }
            index += 1;
            skip = 0;
        }
    })();
    let cancelled = control.stop.load(Ordering::Relaxed);
    control.stop();
    let _ = finish_process(&control.process, true);
    if let Some(worker) = prefetch {
        let _ = worker.join();
    }
    let _ = finish_process(&control.encoder, true);
    if let Err(error) = result {
        if !cancelled {
            let _ = sender.try_send(PlaybackEvent::Error(error));
            context.request_repaint();
        }
    }
}

fn load_thumbnail(
    path: &std::path::Path,
    media_type: folder::MediaType,
) -> Result<egui::ColorImage, String> {
    const WIDTH: usize = 112;
    const HEIGHT: usize = 63;
    match media_type {
        folder::MediaType::Image => {
            let image = image::open(path)
                .map_err(|error| format!("图片无法读取：{error}"))?
                .thumbnail(WIDTH as u32, HEIGHT as u32)
                .to_rgba8();
            Ok(egui::ColorImage::from_rgba_unmultiplied(
                [image.width() as usize, image.height() as usize],
                image.as_raw(),
            ))
        }
        folder::MediaType::Video => {
            let executable = std::env::var_os("FOLDER_FFMPEG").unwrap_or_else(|| "ffmpeg".into());
            let output = std::process::Command::new(executable)
                .args(["-hide_banner", "-loglevel", "error", "-i"])
                .arg(path)
                .args([
                    "-map",
                    "0:v:0",
                    "-an",
                    "-sn",
                    "-dn",
                    "-frames:v",
                    "1",
                    "-vf",
                    "scale=112:63:force_original_aspect_ratio=decrease,pad=112:63:(ow-iw)/2:(oh-ih)/2",
                    "-f",
                    "rawvideo",
                    "-pix_fmt",
                    "rgb24",
                    "-",
                ])
                .output()
                .map_err(|error| format!("无法启动 FFmpeg：{error}"))?;
            if !output.status.success() {
                let error = String::from_utf8_lossy(&output.stderr).trim().to_string();
                return Err(if error.is_empty() {
                    format!("FFmpeg 退出码：{}", output.status)
                } else {
                    error
                });
            }
            if output.stdout.len() != WIDTH * HEIGHT * 3 {
                return Err(format!(
                    "FFmpeg 缩略帧大小不正确：{} 字节",
                    output.stdout.len()
                ));
            }
            Ok(egui::ColorImage::from_rgb([WIDTH, HEIGHT], &output.stdout))
        }
        folder::MediaType::Unknown => Err("不支持预览此文件".to_string()),
    }
}

fn load_preview_image(
    path: &std::path::Path,
    media_type: folder::MediaType,
    seconds: f64,
    control: &PlaybackControl,
    cache: Option<&ProxyCache>,
    size: ProxySize,
) -> Result<(egui::ColorImage, Option<f64>), String> {
    let image = match media_type {
        folder::MediaType::Image => {
            image::open(path).map_err(|error| format!("图片无法读取：{error}"))?
        }
        folder::MediaType::Video => {
            return extract_video_frame(
                path,
                seconds,
                control,
                cache.ok_or("请先选择代理缓存位置")?,
                size,
            );
        }
        folder::MediaType::Unknown => return Err("不支持预览此文件".to_string()),
    };
    let image = image.thumbnail(960, 540).to_rgba8();
    Ok((
        egui::ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            image.as_raw(),
        ),
        None,
    ))
}

fn extract_video_frame(
    path: &std::path::Path,
    seconds: f64,
    control: &PlaybackControl,
    cache: &ProxyCache,
    size: ProxySize,
) -> Result<(egui::ColorImage, Option<f64>), String> {
    let (mut index, mut frame) = seek_frame(seconds)?;
    let mut chunk = cache.ensure_chunk(path, index, size, &control.stop, &control.encoder)?;
    // The slider includes the duration endpoint. Show the last frame there.
    if chunk.is_none() && index > 0 {
        index -= 1;
        chunk = cache.ensure_chunk(path, index, size, &control.stop, &control.encoder)?;
        frame = u64::MAX;
    }
    let chunk = chunk.ok_or("此位置没有可预览的视频帧")?;
    let target = frame.min(chunk.frame_count.saturating_sub(1));
    let mut stdout = spawn_cached_decoder(&chunk, control)?;
    let result = (|| {
        let mut rgba = vec![0; size.width * size.height * 4];
        for _ in 0..=target {
            if control.stop.load(Ordering::Relaxed) {
                return Err("预览已取消".into());
            }
            stdout
                .read_exact(&mut rgba)
                .map_err(|error| format!("无法读取代理预览：{error}"))?;
        }
        Ok((
            egui::ColorImage::from_rgba_unmultiplied([size.width, size.height], &rgba),
            Some(chunk.start_seconds + target as f64 / PROXY_FPS),
        ))
    })();
    drop(stdout);
    let _ = finish_process(&control.process, true);
    result
}

fn application_icon() -> egui::IconData {
    let image = image::load_from_memory(include_bytes!("../assets/app-icon.png"))
        .expect("bundled application icon must be a valid PNG")
        .into_rgba8();
    egui::IconData {
        width: image.width(),
        height: image.height(),
        rgba: image.into_raw(),
    }
}

fn configure_chinese_font(context: &egui::Context) {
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

fn media_type_label(media_type: folder::MediaType) -> &'static str {
    media_type.label()
}

fn status_color(status: folder::MediaStatus) -> egui::Color32 {
    match status {
        folder::MediaStatus::Ready => egui::Color32::from_rgb(50, 160, 80),
        folder::MediaStatus::ZeroSize
        | folder::MediaStatus::Unsupported
        | folder::MediaStatus::MissingDate => egui::Color32::from_rgb(210, 60, 60),
    }
}

fn format_thumbnail_duration(seconds: Option<f64>) -> Option<String> {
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

fn draw_thumbnail_duration(ui: &egui::Ui, thumbnail_rect: egui::Rect, duration: &str) {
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

fn format_duration(seconds: f64) -> String {
    let total_seconds = seconds.max(0.0).round() as u64;
    let minutes = total_seconds / 60;
    let seconds = total_seconds % 60;
    format!("{minutes:02}:{seconds:02}")
}

fn init_project(path: PathBuf) -> Result<(), String> {
    let root = canonical_project_path(&path)?;
    let config_path = AppConfig::default_path()?;
    let mut registry = ProjectRegistry::load(config_path)?;
    let project = registry.register(&root)?;
    registry.save()?;

    println!("已注册项目：{}", project.name);
    println!("项目目录：{}", project.root.display());
    print_scan(&root)
}

fn scan_project(path: PathBuf) -> Result<(), String> {
    let root = canonical_project_path(&path)?;
    print_scan(&root)
}

fn print_scan(root: &std::path::Path) -> Result<(), String> {
    let scanner = MediaScanner::new(ScanOptions::default());
    let report = scanner.scan(root)?;

    println!("发现素材：{} 个", report.items.len());
    println!("扫描警告：{} 个", report.warnings.len());
    println!();
    println!("状态       类型   大小       相对路径");
    println!("---------- ------ ---------- ----------------------------------------");

    for item in &report.items {
        println!(
            "{:<10} {:<6} {:>10} {}",
            item.status.label(),
            item.media_type.label(),
            human_size(item.size),
            item.relative_path.display()
        );
        if let Some(metadata) = &item.metadata {
            println!(
                "{:<10} {:<6} {:>10} {}",
                "媒体信息",
                "",
                metadata
                    .duration_seconds
                    .map(format_duration)
                    .unwrap_or_else(|| "未知".to_string()),
                format!(
                    "{}x{}, 视频={}, 音频={}",
                    metadata
                        .width
                        .map(|value| value.to_string())
                        .unwrap_or_else(|| "?".to_string()),
                    metadata
                        .height
                        .map(|value| value.to_string())
                        .unwrap_or_else(|| "?".to_string()),
                    metadata.video_codec.as_deref().unwrap_or("未知"),
                    if metadata.has_audio {
                        metadata.audio_codec.as_deref().unwrap_or("有音频")
                    } else {
                        "无音频"
                    }
                )
            );
        }
        if let Some(error) = &item.probe_error {
            println!("{:<10} {:<6} {:>10} {}", "媒体分析", "", "", error);
        }
    }

    for warning in report.warnings {
        eprintln!("扫描警告：{warning}");
    }

    Ok(())
}

fn list_projects() -> Result<(), String> {
    let path = AppConfig::default_path()?;
    let registry = ProjectRegistry::load(path)?;

    if registry.projects().is_empty() {
        println!("尚未注册项目。请运行：folder init <项目目录>");
        return Ok(());
    }

    for project in registry.projects() {
        println!(
            "{}\t{}\t{}",
            project.id,
            project.name,
            project.root.display()
        );
    }
    Ok(())
}

fn canonical_project_path(path: &std::path::Path) -> Result<PathBuf, String> {
    if !path.exists() {
        return Err(format!("项目目录不存在：{}", path.display()));
    }
    if !path.is_dir() {
        return Err(format!("项目路径不是目录：{}", path.display()));
    }
    path.canonicalize()
        .map_err(|error| format!("无法读取项目目录：{error}"))
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod thumbnail_duration_tests {
    use super::format_thumbnail_duration;

    #[test]
    fn duration_badges_handle_seconds_minutes_and_hours() {
        for (seconds, expected) in [
            (0.0, "00:00"),
            (9.9, "00:09"),
            (59.99, "00:59"),
            (60.0, "01:00"),
            (3599.99, "59:59"),
            (3600.0, "1:00:00"),
            (3661.9, "1:01:01"),
            (360000.0, "100:00:00"),
        ] {
            assert_eq!(
                format_thumbnail_duration(Some(seconds)).as_deref(),
                Some(expected)
            );
        }
    }

    #[test]
    fn unavailable_and_invalid_durations_do_not_show_a_false_length() {
        for seconds in [
            None,
            Some(-1.0),
            Some(f64::NAN),
            Some(f64::INFINITY),
            Some(f64::NEG_INFINITY),
            Some(f64::MAX),
        ] {
            assert_eq!(format_thumbnail_duration(seconds), None);
        }
    }
}

#[cfg(test)]
mod playback_tests {
    use super::*;
    static NEXT_FIXTURE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn stop_synchronizes_with_the_paused_predicate_check() {
        let control = Arc::new(PlaybackControl::default());
        let mut paused = control.paused.lock().unwrap();
        *paused = true;
        let (entered_sender, entered_receiver) = mpsc::sync_channel(1);
        let (done_sender, done_receiver) = mpsc::sync_channel(1);
        let stopping = Arc::clone(&control);
        let stopper = thread::spawn(move || {
            entered_sender.send(()).unwrap();
            stopping.stop();
            done_sender.send(()).unwrap();
        });
        entered_receiver
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        // A waiter still owns the mutex after checking its predicate. Stop
        // must not publish/notify until wait atomically releases that mutex.
        let finished_while_locked = done_receiver.recv_timeout(Duration::from_millis(100));
        let stopped_while_locked = control.stop.load(Ordering::Relaxed);
        let (paused, _) = control
            .wake
            .wait_timeout_while(paused, Duration::from_secs(2), |_| {
                !control.stop.load(Ordering::Relaxed)
            })
            .unwrap();
        let stopped_after_wait = control.stop.load(Ordering::Relaxed);
        drop(paused);
        stopper.join().unwrap();
        assert!(matches!(
            finished_while_locked,
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        assert!(!stopped_while_locked);
        assert!(stopped_after_wait, "stop must wake the paused waiter");
    }

    #[test]
    fn stop_cancels_both_paused_wait_paths() {
        let control = Arc::new(PlaybackControl::default());
        control.pause();
        let (sender, receiver) = mpsc::channel();
        let waiting = Arc::clone(&control);
        let first_sender = sender.clone();
        let first = thread::spawn(move || {
            first_sender.send(waiting.wait_until_playing()).unwrap();
        });
        let waiting = Arc::clone(&control);
        let second = thread::spawn(move || {
            let mut deadline = Instant::now() + Duration::from_secs(60);
            sender.send(waiting.wait_for_frame(&mut deadline)).unwrap();
        });
        control.stop();
        assert!(!receiver.recv_timeout(Duration::from_secs(2)).unwrap());
        assert!(!receiver.recv_timeout(Duration::from_secs(2)).unwrap());
        first.join().unwrap();
        second.join().unwrap();
    }

    #[test]
    fn stop_recovers_a_poisoned_pause_mutex() {
        let control = Arc::new(PlaybackControl::default());
        let poisoning = Arc::clone(&control);
        assert!(
            thread::spawn(move || {
                let _paused = poisoning.paused.lock().unwrap();
                panic!("poison pause state for cancellation test");
            })
            .join()
            .is_err()
        );
        control.stop();
        assert!(control.stop.load(Ordering::Relaxed));
        assert!(!control.wait_until_playing());
        assert!(!control.wait_for_frame(&mut Instant::now()));
    }

    #[test]
    fn stop_does_not_wait_for_decoder_or_encoder_slots() {
        let control = Arc::new(PlaybackControl::default());
        let decoder = control.process.lock().unwrap();
        let encoder = control.encoder.lock().unwrap();
        let (done_sender, done_receiver) = mpsc::sync_channel(1);
        let stopping = Arc::clone(&control);
        let stopper = thread::spawn(move || {
            stopping.stop();
            done_sender.send(()).unwrap();
        });
        let stopped_while_slots_locked = done_receiver.recv_timeout(Duration::from_secs(2));
        drop(decoder);
        drop(encoder);
        stopper.join().unwrap();
        assert!(stopped_while_slots_locked.is_ok());
        assert!(control.stop.load(Ordering::Relaxed));
    }

    const TEST_SIZE: ProxySize = ProxySize {
        width: 160,
        height: 90,
    };

    struct Fixture {
        directory: PathBuf,
        source: PathBuf,
        cache: Arc<ProxyCache>,
    }

    impl Fixture {
        fn new() -> Option<Self> {
            Self::with_source_filter("testsrc2=duration=9:size=160x90:rate=24")
        }

        fn with_source_filter(filter: &str) -> Option<Self> {
            let executable = env::var_os("FOLDER_FFMPEG").unwrap_or_else(|| "ffmpeg".into());
            let version = match std::process::Command::new(&executable)
                .arg("-version")
                .output()
            {
                Ok(output) => output,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    eprintln!("FFmpeg unavailable; skipping playback integration test");
                    return None;
                }
                Err(error) => panic!("cannot check FFmpeg: {error}"),
            };
            assert!(version.status.success(), "FFmpeg -version failed");
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let sequence = NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed);
            let directory = env::temp_dir().join(format!(
                "folder-playback-{}-{unique}-{sequence}",
                std::process::id()
            ));
            std::fs::create_dir(&directory).unwrap();
            let fixture = Self {
                source: directory.join("source.mp4"),
                cache: Arc::new(ProxyCache::new(directory.join("cache"))),
                directory,
            };
            let output = std::process::Command::new(&executable)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-nostdin",
                    "-f",
                    "lavfi",
                    "-i",
                    filter,
                    "-c:v",
                    "mpeg4",
                    "-q:v",
                    "2",
                    "-threads",
                    "2",
                ])
                .arg(&fixture.source)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "fixture encoding failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            Some(fixture)
        }

        fn playback(&self, seconds: f64) -> PlaybackRun {
            let control = Arc::new(PlaybackControl::default());
            let (sender, receiver) = mpsc::sync_channel(64);
            let worker_control = Arc::clone(&control);
            let source = self.source.clone();
            let cache = Arc::clone(&self.cache);
            let worker = thread::spawn(move || {
                run_proxy_decoder(
                    source,
                    seconds,
                    false,
                    TEST_SIZE,
                    worker_control,
                    sender,
                    egui::Context::default(),
                    cache,
                )
            });
            PlaybackRun {
                control,
                receiver,
                worker: Some(worker),
            }
        }

        fn paused_app(&self) -> FolderApp {
            let mut app = FolderApp::default();
            app.preferences.autoplay = false;
            app.proxy_cache = Some(Arc::clone(&self.cache));
            app.preview_available_width = 640.0;
            app.items.push(folder::MediaItem {
                relative_path: PathBuf::from("source.mp4"),
                absolute_path: self.source.clone(),
                media_type: folder::MediaType::Video,
                status: folder::MediaStatus::Ready,
                size: std::fs::metadata(&self.source).unwrap().len(),
                modified: None,
                metadata: None,
                probe_error: None,
            });
            app.selected = Some(0);
            app
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }

    struct PlaybackRun {
        control: Arc<PlaybackControl>,
        receiver: Receiver<PlaybackEvent>,
        worker: Option<thread::JoinHandle<()>>,
    }

    impl PlaybackRun {
        fn frame(&self) -> PlaybackFrame {
            loop {
                match self
                    .receiver
                    .recv_timeout(Duration::from_secs(10))
                    .expect("playback did not produce a frame")
                {
                    PlaybackEvent::Frame(frame) => {
                        assert_eq!(frame.size, TEST_SIZE);
                        assert_eq!(frame.rgba.len(), TEST_SIZE.width * TEST_SIZE.height * 4);
                        return frame;
                    }
                    PlaybackEvent::Error(error) => panic!("{error}"),
                    PlaybackEvent::Warning(message) => eprintln!("playback warning: {message}"),
                }
            }
        }

        fn stop_and_check(&mut self) {
            self.control.stop();
            if let Some(worker) = self.worker.take() {
                worker.join().unwrap();
            }
            assert!(self.control.process.lock().unwrap().is_none());
            assert!(self.control.encoder.lock().unwrap().is_none());
            assert!(self.control.audio.lock().unwrap().is_none());
        }
    }

    impl Drop for PlaybackRun {
        fn drop(&mut self) {
            self.control.stop();
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    fn wait_for_still(app: &mut FolderApp, context: &egui::Context) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.preview_request.is_some() {
            app.poll_workers(context);
            assert!(Instant::now() < deadline, "still preview did not finish");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(app.preview_error.is_none(), "{:?}", app.preview_error);
        assert!(app.preview_texture.is_some());
    }

    fn app_playback_frame(app: &FolderApp) -> PlaybackFrame {
        let playback = app.playback.as_ref().expect("playback did not start");
        loop {
            match playback.receiver.recv_timeout(Duration::from_secs(10)) {
                Ok(PlaybackEvent::Frame(frame)) => return frame,
                Ok(PlaybackEvent::Warning(message)) => eprintln!("{message}"),
                Ok(PlaybackEvent::Error(error)) => panic!("{error}"),
                Err(error) => panic!("playback did not produce a frame: {error}"),
            }
        }
    }

    #[test]
    fn foreground_selection_prepares_current_chunk_immediately_and_resizing_refreshes_it() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let context = egui::Context::default();
        let mut app = fixture.paused_app();
        // A previous selection's seek debounce must not delay this selection.
        app.preview_change_at = Some(Instant::now());
        app.update_preview(&context);
        assert_eq!(app.preview_request, Some((fixture.source.clone(), 0)));
        assert!(!app.is_playing && app.playback.is_none());
        assert!(
            app.pending_probes.is_empty(),
            "metadata still has its own debounce"
        );
        wait_for_still(&mut app, &context);
        assert_eq!(app.preview_texture.as_ref().unwrap().size(), [640, 360]);
        let directories = std::fs::read_dir(fixture.directory.join("cache"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        assert_eq!(directories.len(), 1);
        let chunks = std::fs::read_dir(&directories[0])
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "ts"))
            .collect::<Vec<_>>();
        assert_eq!(
            chunks.len(),
            1,
            "the foreground still request only prepares its current chunk"
        );
        assert_eq!(
            chunks[0].file_name().unwrap(),
            "chunk-00000000000000000000.ts"
        );
        let modified = std::fs::metadata(&chunks[0]).unwrap().modified().unwrap();

        // A loaded still at the same timestamp must refresh when its size changes,
        // without starting playback for a paused selection.
        app.preview_available_width = 800.0;
        app.update_preview(&context);
        assert!(app.preview_request.is_some());
        assert!(!app.is_playing && app.playback.is_none());
        wait_for_still(&mut app, &context);
        assert_eq!(app.preview_texture.as_ref().unwrap().size(), [854, 480]);

        // Returning to the original size reuses the already completed chunk.
        app.preview_available_width = 640.0;
        app.update_preview(&context);
        wait_for_still(&mut app, &context);
        assert_eq!(
            std::fs::metadata(&chunks[0]).unwrap().modified().unwrap(),
            modified
        );
    }

    fn wait_for_selected_buffer(app: &mut FolderApp, context: &egui::Context) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            app.poll_workers(context);
            app.update_selected_proxy(context);
            match app.selected_proxy.as_ref().unwrap().status() {
                IdleProxyStatus::Complete => break,
                IdleProxyStatus::Error { message, .. } => panic!("{message}"),
                _ => {}
            }
            assert!(
                Instant::now() < deadline,
                "selected video did not finish buffering"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn paused_selection_buffers_to_end_even_with_project_idle_render_disabled() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let context = egui::Context::default();
        let mut app = fixture.paused_app();
        app.preferences.proxy.idle_render = false;
        app.update_preview(&context);
        app.update_selected_proxy(&context);
        assert!(app.selected_proxy.is_some());
        assert_eq!(
            app.selected_proxy.as_ref().unwrap().status(),
            IdleProxyStatus::Waiting
        );
        wait_for_still(&mut app, &context);
        wait_for_selected_buffer(&mut app, &context);
        assert!(!app.is_playing && app.playback.is_none());
        assert_eq!(
            fixture
                .cache
                .completed_ranges(&fixture.source, ProxySize::for_preview_width(640.0))
                .unwrap(),
            vec![(0.0, 9.0)],
        );
        // Advancing the playhead must not restart the completed fill or change
        // the original starting chunk. Explicit seeks use stop_playback below.
        app.preview_seconds = 5.0;
        app.update_selected_proxy(&context);
        assert_eq!(app.selected_proxy_scope.as_ref().unwrap().start_chunk, 0);
        assert_eq!(
            app.selected_proxy.as_ref().unwrap().status(),
            IdleProxyStatus::Complete
        );
        app.stop_playback();
        assert!(app.selected_proxy.is_none());
    }

    #[test]
    fn explicit_seek_restarts_selected_buffer_from_new_chunk_and_drops_stale_preparation() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let context = egui::Context::default();
        let mut app = fixture.paused_app();
        app.update_preview(&context);
        app.update_selected_proxy(&context);
        let old_preview = Arc::clone(app.preview_control.as_ref().unwrap());
        let old_generation = app.preview_generation;
        app.preview_seconds = 6.1;
        app.stop_playback();
        assert!(old_preview.stop.load(Ordering::Relaxed));
        assert!(app.selected_proxy.is_none());
        assert_ne!(app.preview_generation, old_generation);
        app.update_preview(&context);
        app.update_selected_proxy(&context);
        assert_eq!(app.selected_proxy_scope.as_ref().unwrap().start_chunk, 3);
        wait_for_still(&mut app, &context);
        wait_for_selected_buffer(&mut app, &context);
        assert!(!app.is_playing);
        let ranges = fixture
            .cache
            .completed_ranges(&fixture.source, ProxySize::for_preview_width(640.0))
            .unwrap();
        assert!(
            ranges.contains(&(6.0, 9.0)),
            "missing forward buffer: {ranges:?}"
        );
        assert!(
            ranges
                .iter()
                .all(|(start, end)| *end <= 2.0 || *start >= 6.0),
            "seek unexpectedly filled the skipped middle: {ranges:?}"
        );
    }

    #[test]
    fn play_preserves_matching_preparation_and_stop_still_cancels_both_workers() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let context = egui::Context::default();
        let mut app = fixture.paused_app();
        app.update_preview(&context);
        let preparation = Arc::clone(app.preview_control.as_ref().unwrap());
        let generation = app.preview_generation;
        let item = app.items[0].clone();
        app.toggle_playback(&item, &context);
        assert!(Arc::ptr_eq(
            app.preview_control.as_ref().unwrap(),
            &preparation
        ));
        assert!(!preparation.stop.load(Ordering::Relaxed));
        assert_eq!(app.preview_generation, generation);
        assert_eq!(app.preview_request, Some((fixture.source.clone(), 0)));
        let frame = app_playback_frame(&app);
        assert_eq!(frame.seconds, 0.0);
        assert_eq!(frame.size, ProxySize::for_preview_width(640.0));
        let playback = Arc::clone(&app.playback.as_ref().unwrap().control);
        app.stop_playback();
        assert!(preparation.stop.load(Ordering::Relaxed));
        assert!(playback.stop.load(Ordering::Relaxed));
        assert_ne!(app.preview_generation, generation);
        app.poll_workers(&context);
        assert!(
            app.preview_texture.is_none(),
            "stale preparation result was accepted"
        );
    }

    #[test]
    fn seek_selection_and_resolution_changes_cancel_obsolete_preparation() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let context = egui::Context::default();
        let mut app = fixture.paused_app();
        app.update_preview(&context);
        let initial = Arc::clone(app.preview_control.as_ref().unwrap());
        app.preview_seconds = 2.1;
        app.update_preview(&context);
        assert!(initial.stop.load(Ordering::Relaxed));
        assert_eq!(app.preview_request, Some((fixture.source.clone(), 2100)));

        let seek = Arc::clone(app.preview_control.as_ref().unwrap());
        app.preview_available_width = 800.0;
        app.update_preview(&context);
        assert!(seek.stop.load(Ordering::Relaxed));
        assert_eq!(
            app.preview_proxy_size,
            Some(ProxySize::for_preview_width(800.0))
        );
        assert!(!app.is_playing);

        let resized = Arc::clone(app.preview_control.as_ref().unwrap());
        let second_path = fixture.directory.join("second.mp4");
        std::fs::copy(&fixture.source, &second_path).unwrap();
        let mut second = app.items[0].clone();
        second.absolute_path = second_path.clone();
        second.relative_path = PathBuf::from("second.mp4");
        app.items.push(second);
        app.selected = Some(1);
        app.update_preview(&context);
        assert!(resized.stop.load(Ordering::Relaxed));
        assert_eq!(app.preview_request, Some((second_path, 0)));
        wait_for_still(&mut app, &context);
        assert_eq!(app.preview_seconds, 0.0);
        assert!(!app.is_playing);
    }

    #[test]
    fn play_rejects_wrong_size_preparation_and_resize_preserves_play_intent() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let context = egui::Context::default();
        let mut app = fixture.paused_app();
        app.update_preview(&context);
        let preparation = Arc::clone(app.preview_control.as_ref().unwrap());
        app.preview_available_width = 800.0;
        let item = app.items[0].clone();
        app.toggle_playback(&item, &context);
        assert!(preparation.stop.load(Ordering::Relaxed));
        assert_eq!(
            app_playback_frame(&app).size,
            ProxySize::for_preview_width(800.0)
        );

        let playback = Arc::clone(&app.playback.as_ref().unwrap().control);
        app.preview_seconds = 0.5;
        app.preview_available_width = 640.0;
        app.update_preview(&context);
        assert!(playback.stop.load(Ordering::Relaxed));
        assert!(app.is_playing);
        let frame = app_playback_frame(&app);
        assert_eq!(frame.size, ProxySize::for_preview_width(640.0));
        assert_eq!(frame.seconds, 0.5);
        app.stop_playback();
    }

    #[test]
    fn paused_playback_resize_replaces_visible_frame_when_still_is_ready() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let context = egui::Context::default();
        let mut app = fixture.paused_app();
        app.update_preview(&context);
        let item = app.items[0].clone();
        app.toggle_playback(&item, &context);
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.playback_texture.is_none() {
            app.poll_playback(&context);
            assert!(
                Instant::now() < deadline,
                "playback texture was not displayed"
            );
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(app.playback_texture.as_ref().unwrap().size(), [640, 360]);
        app.toggle_playback(&item, &context);
        assert!(!app.is_playing);

        app.preview_available_width = 800.0;
        app.update_preview(&context);
        assert!(
            app.playback_texture.is_some(),
            "retain the old frame while loading"
        );
        wait_for_still(&mut app, &context);
        assert!(!app.is_playing && app.playback.is_none());
        assert!(app.playback_texture.is_none());
        let visible = app
            .playback_texture
            .as_ref()
            .or(app.preview_texture.as_ref());
        assert_eq!(visible.unwrap().size(), [854, 480]);
    }

    #[test]
    fn playback_crosses_proxy_chunk_boundary_in_source_time() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let mut playback = fixture.playback(1.9);
        for index in 46..52 {
            let frame = playback.frame();
            assert!(
                (frame.seconds - index as f64 / 24.0).abs() < 1e-8,
                "unexpected source time {} for frame {index}",
                frame.seconds
            );
        }
        playback.stop_and_check();
    }

    #[test]
    fn nonaligned_seek_uses_the_next_proxy_frame() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let mut playback = fixture.playback(5.14);
        assert!((playback.frame().seconds - 124.0 / 24.0).abs() < 1e-8);
        assert!((playback.frame().seconds - 125.0 / 24.0).abs() < 1e-8);
        playback.stop_and_check();
    }

    #[test]
    fn pause_resume_keeps_decoder_and_paces_frames() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let mut playback = fixture.playback(0.5);
        let first = playback.frame();
        let process_id = playback
            .control
            .process
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .id();
        playback.control.pause();
        thread::sleep(Duration::from_millis(50));
        while let Ok(event) = playback.receiver.try_recv() {
            if let PlaybackEvent::Error(error) = event {
                panic!("{error}");
            }
        }
        assert!(matches!(
            playback.receiver.recv_timeout(Duration::from_millis(150)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        playback.control.resume();
        let resumed = playback.frame();
        assert!(resumed.seconds > first.seconds);
        let start = Instant::now();
        for offset in 1..=3 {
            let next = playback.frame();
            assert!((next.seconds - resumed.seconds - offset as f64 / 24.0).abs() < 1e-8);
        }
        assert!(
            start.elapsed() >= Duration::from_millis(80),
            "frames burst after resume instead of following the playback clock"
        );
        assert_eq!(
            playback
                .control
                .process
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .id(),
            process_id
        );
        playback.stop_and_check();
    }

    #[test]
    fn playback_finishes_at_last_partial_chunk() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let mut playback = fixture.playback(7.9);
        let mut times = Vec::new();
        loop {
            match playback.receiver.recv_timeout(Duration::from_secs(10)) {
                Ok(PlaybackEvent::Frame(frame)) => times.push(frame.seconds),
                Ok(PlaybackEvent::Warning(message)) => eprintln!("playback warning: {message}"),
                Ok(PlaybackEvent::Error(error)) => panic!("{error}"),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => panic!("playback did not finish at EOF"),
            }
        }
        assert_eq!(times.len(), 26);
        for (offset, seconds) in times.iter().enumerate() {
            assert!((*seconds - (190 + offset) as f64 / 24.0).abs() < 1e-8);
        }
        assert!(times.last().copied().unwrap() < 9.0);
        playback.stop_and_check();
    }

    #[test]
    fn still_preview_reuses_chunk_and_cleans_decoder() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let control = PlaybackControl::default();
        let first = extract_video_frame(&fixture.source, 5.14, &control, &fixture.cache, TEST_SIZE)
            .unwrap();
        let second =
            extract_video_frame(&fixture.source, 5.14, &control, &fixture.cache, TEST_SIZE)
                .unwrap();
        assert_eq!(first.0.size, [160, 90]);
        assert_eq!(first.0.pixels, second.0.pixels);
        assert!((first.1.unwrap() - 124.0 / PROXY_FPS).abs() < 1e-8);
        assert_eq!(first.1, second.1);
        assert!(control.process.lock().unwrap().is_none());
        assert!(control.encoder.lock().unwrap().is_none());
    }

    #[test]
    fn eof_still_uses_actual_proxy_timestamp_for_marking_and_backward_step() {
        let Some(fixture) =
            Fixture::with_source_filter("testsrc2=duration=8.96:size=160x90:rate=25")
        else {
            return;
        };
        let control = PlaybackControl::default();
        let preview = load_preview_image(
            &fixture.source,
            folder::MediaType::Video,
            8.96,
            &control,
            Some(&fixture.cache),
            TEST_SIZE,
        )
        .unwrap();
        // 224 source frames at 25fps produce 215 proxy frames, not ceil(8.96*24).
        let actual_seconds = 214.0 / PROXY_FPS;
        assert!((preview.1.unwrap() - actual_seconds).abs() < 1e-8);

        let context = egui::Context::default();
        let mut app = FolderApp::default();
        app.items.push(folder::MediaItem {
            relative_path: PathBuf::from("source.mp4"),
            absolute_path: fixture.source.clone(),
            media_type: folder::MediaType::Video,
            status: folder::MediaStatus::Ready,
            size: std::fs::metadata(&fixture.source).unwrap().len(),
            modified: None,
            metadata: Some(folder::MediaMetadata {
                duration_seconds: Some(8.96),
                width: Some(160),
                height: Some(90),
                video_codec: Some("mpeg4".into()),
                audio_codec: None,
                has_audio: false,
                capture_time: None,
            }),
            probe_error: None,
        });
        app.selected = Some(0);
        app.preview_path = Some(fixture.source.clone());
        app.proxy_cache = Some(Arc::clone(&fixture.cache));
        app.preview_seconds = 8.96;
        app.preview_generation = 4;
        app.preview_request = Some((fixture.source.clone(), 8960));
        app.worker_sender
            .send(WorkerResult::Preview(
                3,
                fixture.source.clone(),
                8960,
                Ok(preview.clone()),
            ))
            .unwrap();
        app.poll_workers(&context);
        assert_eq!(app.preview_seconds, 8.96);
        assert!(app.preview_texture.is_none());
        app.worker_sender
            .send(WorkerResult::Preview(
                4,
                fixture.source.clone(),
                8960,
                Ok(preview.clone()),
            ))
            .unwrap();
        app.poll_workers(&context);
        assert!((app.preview_seconds - actual_seconds).abs() < 1e-8);
        assert_eq!(
            app.loaded_preview_seconds,
            Some((actual_seconds * 1000.0) as u64 as f64 / 1000.0)
        );
        app.mark_video_range(true);
        assert_eq!(app.split_in, Some(actual_seconds));
        app.update_preview(&context);
        assert!(
            app.preview_request.is_none(),
            "the snapped still must not reload"
        );

        let previous = stepped_preview_seconds(app.preview_seconds, 8.96, false).unwrap();
        assert!((previous - 213.0 / PROXY_FPS).abs() < 1e-8);
        let previous_preview = extract_video_frame(
            &fixture.source,
            previous,
            &control,
            &fixture.cache,
            TEST_SIZE,
        )
        .unwrap();
        assert!((previous_preview.1.unwrap() - previous).abs() < 1e-8);
        assert_ne!(preview.0.pixels, previous_preview.0.pixels);
        assert!(control.process.lock().unwrap().is_none());
        assert!(control.encoder.lock().unwrap().is_none());
    }

    #[test]
    fn seek_frame_rounds_up_and_rejects_invalid_positions() {
        assert_eq!(seek_frame(0.0).unwrap(), (0, 0));
        assert_eq!(seek_frame(1.9).unwrap(), (0, 46));
        assert_eq!(seek_frame(1.99).unwrap(), (1, 0));
        assert_eq!(seek_frame(2.0).unwrap(), (1, 0));
        assert_eq!(seek_frame(3.9).unwrap(), (1, 46));
        assert_eq!(seek_frame(3.99).unwrap(), (2, 0));
        assert_eq!(seek_frame(4.0).unwrap(), (2, 0));
        assert_eq!(seek_frame(5.14).unwrap(), (2, 28));
        assert_eq!(seek_frame(124.0 / 24.0).unwrap(), (2, 28));
        for invalid in [
            -0.1,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            u32::MAX as f64 + 1.0,
        ] {
            assert!(seek_frame(invalid).is_err());
        }
    }

    #[test]
    fn proxy_size_tracks_preview_width_thresholds() {
        assert_eq!(
            ProxySize::for_preview_width(699.0),
            ProxySize {
                width: 640,
                height: 360
            }
        );
        assert_eq!(
            ProxySize::for_preview_width(700.0),
            ProxySize {
                width: 854,
                height: 480
            }
        );
        assert_eq!(
            ProxySize::for_preview_width(1099.0),
            ProxySize {
                width: 854,
                height: 480
            }
        );
        assert_eq!(
            ProxySize::for_preview_width(1100.0),
            ProxySize {
                width: 1280,
                height: 720
            }
        );
    }
}
