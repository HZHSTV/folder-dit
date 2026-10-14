#[cfg(test)]
mod label_tests;
#[cfg(test)]
mod project_tests;
use eframe::egui;
use folder::media_identity::{
    ScannedMediaIdentity, reconcile_media_identities, scan_media_identities,
};
use folder::preferences::ProjectConfig;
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
use std::time::{Duration, Instant};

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
    loaded_preview_seconds: Option<f64>,
    playback: Option<PlaybackState>,
    playback_texture: Option<egui::TextureHandle>,
    is_playing: bool,
    worker_sender: Sender<WorkerResult>,
    worker_receiver: Receiver<WorkerResult>,
    pending_probes: HashSet<PathBuf>,
    thumbnails: std::collections::HashMap<PathBuf, egui::TextureHandle>,
    pending_thumbnails: HashSet<PathBuf>,
    failed_thumbnails: HashSet<PathBuf>,
    preview_request: Option<(PathBuf, u64)>,
    preview_change_at: Option<Instant>,
    selected_at: Option<Instant>,
    preview_available_width: f32,
    text_input_focused: bool,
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

enum WorkerResult {
    Scan(
        u64,
        PathBuf,
        Result<(folder::ScanReport, Vec<ScannedMediaIdentity>), String>,
    ),
    Probe(PathBuf, Result<folder::MediaMetadata, folder::ProbeError>),
    ImageValidation(PathBuf, Result<(), String>),
    Preview(PathBuf, u64, Result<egui::ColorImage, String>),
    Thumbnail(PathBuf, Result<egui::ColorImage, String>),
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
    audio: Mutex<Option<std::process::Child>>,
}

impl PlaybackControl {
    fn pause(&self) {
        if let Ok(mut paused) = self.paused.lock() {
            *paused = true;
        }
        self.stop_audio();
    }

    fn resume(&self) {
        if let Ok(mut paused) = self.paused.lock() {
            *paused = false;
        }
        self.wake.notify_all();
    }

    fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        self.wake.notify_all();
        if let Ok(mut process) = self.process.lock() {
            if let Some(child) = process.as_mut() {
                let _ = child.kill();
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ProxySize {
    width: usize,
    height: usize,
}

impl ProxySize {
    fn for_preview_width(width: f32) -> Self {
        if width >= 1100.0 {
            Self {
                width: 1280,
                height: 720,
            }
        } else if width >= 700.0 {
            Self {
                width: 854,
                height: 480,
            }
        } else {
            Self {
                width: 640,
                height: 360,
            }
        }
    }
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
            loaded_preview_seconds: None,
            playback: None,
            playback_texture: None,
            is_playing: false,
            worker_sender,
            worker_receiver,
            pending_probes: HashSet::new(),
            thumbnails: std::collections::HashMap::new(),
            pending_thumbnails: HashSet::new(),
            failed_thumbnails: HashSet::new(),
            preview_request: None,
            preview_change_at: None,
            selected_at: None,
            preview_available_width: 800.0,
            text_input_focused: false,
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
    fn new(creation_context: &eframe::CreationContext<'_>) -> Self {
        configure_chinese_font(&creation_context.egui_ctx);
        Self::default()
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
            .default_size([900.0, 640.0])
            .resizable(true)
            .show(context, |ui| {
                ui.label("分类和镜头类别使用独立标签树。选择左侧标签可编辑；新增根标签或子标签后，在右侧填写并保存。");
                ui.label("快捷键支持 A–Z、0–9 和 Ctrl / Alt / Shift / Cmd 组合。R 用于生成显示名称，D 用于删除，不能分配给标签。");
                ui.add_space(8.0);
                ui.columns(2, |columns| {
                    columns[0].set_min_width(390.0);
                    columns[0].group(|ui| {
                        ui.heading("标签列表");
                        egui::ScrollArea::vertical().max_height(520.0).show(ui, |ui| {
                            for (tree, title) in [(TagTree::Category, "分类"), (TagTree::Shot, "镜头类别")] {
                                ui.separator();
                                ui.horizontal(|ui| {
                                    ui.heading(title);
                                    if ui.small_button("＋ 根标签").clicked() {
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
                                        if ui.small_button("＋ 子级").on_hover_text("在此标签下新增子标签").clicked() {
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
                            if let Err(error) = validate_shortcut(self.draft_rule.shortcut.as_deref().unwrap()) {
                                ui.colored_label(egui::Color32::LIGHT_RED, error);
                            }
                        }
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            if ui.button("保存标签").clicked() {
                                let mut next = self.tags.clone();
                                let mut draft = self.draft_rule.clone();
                                draft.name = draft.name.trim().to_string();
                                draft.shortcut = draft.shortcut.map(|key| key.trim().to_string()).filter(|key| !key.is_empty());
                                match next.upsert(draft) {
                                    Ok(id) => if self.commit_tags(next) {
                                        self.draft_rule = self.tags.rules.iter().find(|r| r.id == id).unwrap().clone();
                                    },
                                    Err(error) => self.message = format!("规则未保存：{error}"),
                                }
                            }
                            if self.draft_rule.id != 0 && ui.button("删除此标签及子级").clicked() {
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
                    if ui.button("重新生成计划").clicked() {
                        self.prepare_organization();
                    }
                    if ui.add_enabled(ready > 0, egui::Button::new("执行可移动项")).clicked() {
                        self.execute_organization(context);
                    }
                    if ui.button("关闭").clicked() {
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

        egui::TopBottomPanel::top("toolbar").show(context, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Folder DIT");
                ui.separator();
                if ui.button("选择项目文件夹").clicked() {
                    self.choose_project_folder(context);
                }
                if ui
                    .add_enabled(
                        self.project_root.is_some() && !self.scanning,
                        egui::Button::new("刷新扫描"),
                    )
                    .clicked()
                {
                    self.scan_current_project(context);
                }
                let rules_button = ui
                    .add_enabled(
                        self.project_root.is_some() && self.tag_path.is_some(),
                        egui::Button::new("标签规则"),
                    )
                    .on_hover_text("请先打开项目文件夹");
                if rules_button.clicked() {
                    self.show_rules = true;
                }
                if ui
                    .add_enabled(
                        self.project_root.is_some() && self.tag_path.is_some(),
                        egui::Button::new("导入 SQLite"),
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
                        egui::Button::new("导出 SQLite"),
                    )
                    .on_hover_text("导出标签、快捷键、素材标记和显示名称映射")
                    .clicked()
                {
                    self.export_tag_database();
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
                ui.heading("素材区");
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            self.project_root.is_some() && self.selected.is_some(),
                            egui::Button::new("生成显示名称 (R)"),
                        )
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
                            egui::Button::new("批量生成显示名称"),
                        )
                        .on_hover_text("按当前标记生成显示名称；原文件名不变")
                        .clicked()
                    {
                        self.rename_all(context);
                    }
                });
                ui.horizontal(|ui| {
                    ui.add_enabled(false, egui::Button::new("分割视频"));
                    if ui
                        .add_enabled(
                            self.project_root.is_some() && self.selected.is_some(),
                            egui::Button::new("移入回收站 (D)"),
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
                            [94.0, 24.0],
                            egui::TextEdit::singleline(&mut self.date_from_query)
                                .hint_text("起始 YYYYMMDD"),
                        )
                        .has_focus();
                    ui.label("至");
                    self.text_input_focused |= ui
                        .add_sized(
                            [94.0, 24.0],
                            egui::TextEdit::singleline(&mut self.date_to_query)
                                .hint_text("结束 YYYYMMDD"),
                        )
                        .has_focus();
                    if ui.small_button("清除").clicked() {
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
                    ui.colored_label(egui::Color32::LIGHT_RED, "日期请使用有效的 YYYYMMDD 格式");
                } else if !self.date_from_query.trim().is_empty()
                    && !self.date_to_query.trim().is_empty()
                    && self.date_from_query > self.date_to_query
                {
                    ui.colored_label(egui::Color32::LIGHT_RED, "起始日期不能晚于结束日期");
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
                        ui.label("暂无素材");
                    });
                } else {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for (index, name) in visible_items {
                            let item = &self.items[index];
                            let display_name = self
                                .tags
                                .display_label(&item.relative_path)
                                .unwrap_or(&name)
                                .to_owned();
                            let thumbnail_path = item.absolute_path.clone();
                            let thumbnail_type = item.media_type;
                            let fully_marked = self
                                .tags
                                .marks
                                .get(&item.relative_path)
                                .is_some_and(|mark| !mark.category.is_empty());
                            let media_label = format!(
                                "{}  {}{}",
                                status_icon(item.status),
                                media_type_label(item.media_type),
                                if fully_marked { "  • 已标记" } else { "" }
                            );
                            let selected = self.selected == Some(index);
                            let abnormal = item.status != folder::MediaStatus::Ready
                                || item.probe_error.is_some()
                                || (selected && self.preview_error.is_some());
                            let marked_video =
                                item.media_type == folder::MediaType::Video && fully_marked;
                            let color_frame = egui::Frame::none()
                                .inner_margin(egui::Margin::same(0.0))
                                .fill(if abnormal {
                                    egui::Color32::from_rgb(255, 224, 224)
                                } else {
                                    egui::Color32::TRANSPARENT
                                })
                                .stroke(if abnormal {
                                    egui::Stroke::new(
                                        1.0_f32,
                                        egui::Color32::from_rgb(238, 150, 150),
                                    )
                                } else if marked_video {
                                    egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(55, 175, 90))
                                } else {
                                    egui::Stroke::NONE
                                });
                            let mut thumbnail_clicked = false;
                            let response = color_frame
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        let thumb_size = egui::vec2(112.0, 63.0);
                                        if let Some(texture) = self.thumbnails.get(&thumbnail_path)
                                        {
                                            thumbnail_clicked = ui
                                                .add(
                                                    egui::Image::new(texture)
                                                        .fit_to_exact_size(thumb_size)
                                                        .sense(egui::Sense::click()),
                                                )
                                                .clicked();
                                        } else {
                                            let (rect, response) = ui.allocate_exact_size(
                                                thumb_size,
                                                egui::Sense::click(),
                                            );
                                            let fill =
                                                if self.failed_thumbnails.contains(&thumbnail_path)
                                                {
                                                    egui::Color32::from_gray(52)
                                                } else {
                                                    egui::Color32::from_gray(38)
                                                };
                                            ui.painter().rect_filled(rect, 2.0, fill);
                                            ui.painter().text(
                                                rect.center(),
                                                egui::Align2::CENTER_CENTER,
                                                if self.failed_thumbnails.contains(&thumbnail_path)
                                                {
                                                    "无预览"
                                                } else {
                                                    "生成中"
                                                },
                                                egui::FontId::proportional(11.0),
                                                egui::Color32::LIGHT_GRAY,
                                            );
                                            thumbnail_clicked = response.clicked();
                                        }
                                        ui.add_space(6.0);
                                        ui.vertical(|ui| {
                                            ui.label(media_label);
                                            ui.add_sized(
                                                [ui.available_width(), 40.0],
                                                egui::Button::new(display_name.clone())
                                                    .selected(selected)
                                                    .truncate()
                                                    .frame(false),
                                            )
                                            .on_hover_text(format!(
                                                "显示名称：{display_name}\n磁盘文件：{name}"
                                            ))
                                        })
                                        .inner
                                    })
                                    .inner
                                })
                                .inner;
                            if response.rect.intersects(ui.clip_rect())
                                && !self.thumbnails.contains_key(&thumbnail_path)
                                && !self.pending_thumbnails.contains(&thumbnail_path)
                                && !self.failed_thumbnails.contains(&thumbnail_path)
                                && self.pending_thumbnails.insert(thumbnail_path.clone())
                            {
                                let sender = self.worker_sender.clone();
                                let context = context.clone();
                                thread::spawn(move || {
                                    let result = load_thumbnail(&thumbnail_path, thumbnail_type);
                                    let _ = sender
                                        .send(WorkerResult::Thumbnail(thumbnail_path, result));
                                    context.request_repaint();
                                });
                            }
                            if selected && self.scroll_to_selected {
                                ui.scroll_to_rect(response.rect, Some(egui::Align::Center));
                                self.scroll_to_selected = false;
                            }
                            if response.clicked() || thumbnail_clicked {
                                self.selected = Some(index);
                                context.request_repaint();
                            }
                        }
                    });
                }
            });

        egui::CentralPanel::default().show(context, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if let Some(index) = self.selected {
                        if let Some(item) = self.items.get(index).cloned() {
                            ui.heading("预览区");
                            ui.add_space(12.0);
                            self.preview_available_width = ui.available_width().min(960.0);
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
                                        "正在加载预览…"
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
                                        egui::Color32::LIGHT_RED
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
                                    ui.horizontal(|ui| {
                                        ui.label("预览时间");
                                        let response = ui.add(
                                            egui::Slider::new(
                                                &mut self.preview_seconds,
                                                0.0..=max_time,
                                            )
                                            .suffix(" 秒"),
                                        );
                                        if response.changed() {
                                            self.loaded_preview_seconds = None;
                                            self.preview_change_at = Some(Instant::now());
                                            if self.playback.is_some() {
                                                self.stop_playback();
                                            }
                                            self.playback_texture = None;
                                            context
                                                .request_repaint_after(Duration::from_millis(150));
                                        }
                                        ui.label(format!(
                                            "{:.2} / {:.2} 秒",
                                            self.preview_seconds, max_time
                                        ));
                                    });
                                }
                            }
                            if item.media_type == folder::MediaType::Video {
                                ui.horizontal(|ui| {
                                    let label = if self.is_playing { "暂停" } else { "播放" };
                                    if ui.button(label).clicked() {
                                        self.toggle_playback(&item, context);
                                    }
                                    ui.label(format!(
                                        "代理 {}p · 24 fps",
                                        ProxySize::for_preview_width(self.preview_available_width)
                                            .height
                                    ));
                                });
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
                                        ui.label("拍摄时间");
                                        ui.label(
                                            metadata.capture_time.as_deref().unwrap_or("未读取到"),
                                        );
                                        ui.end_row();
                                    }
                                    if let Some(error) = &item.probe_error {
                                        ui.label("媒体分析");
                                        ui.colored_label(egui::Color32::LIGHT_RED, error);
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
                                    ui.colored_label(
                                        egui::Color32::LIGHT_RED,
                                        "请输入有效的 YYYYMMDD 日期",
                                    );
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
                                    if ui.button("清除").clicked() {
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
                                        if ui.button(label).clicked() {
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
        self.show_tag_rules(context);
        self.show_organize_plan(context);
    }
}

impl FolderApp {
    fn toggle_playback(&mut self, item: &folder::MediaItem, context: &egui::Context) {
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

    fn load_project_config(&mut self) {
        if let Some(root) = &self.project_root {
            if let Err(error) = ProjectConfig::migrate_legacy(root) {
                self.message = format!("项目设置读取失败：{error}");
            }
        }
    }

    fn choose_project_folder(&mut self, context: &egui::Context) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("选择 Folder DIT 项目文件夹")
            .pick_folder()
        else {
            return;
        };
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
        if self.text_input_focused || self.show_rules || context.wants_keyboard_input() {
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
        let visible: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| self.item_matches_search(item).then_some(index))
            .collect();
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
                WorkerResult::Preview(path, position, result) => {
                    if self.preview_request.as_ref() == Some(&(path.clone(), position)) {
                        self.preview_request = None;
                        let current_position = (self.preview_seconds * 1000.0) as u64;
                        if !self.is_playing
                            && self.preview_path.as_ref() == Some(&path)
                            && current_position == position
                        {
                            match result {
                                Ok(image) => {
                                    self.preview_texture = Some(context.load_texture(
                                        "selected-preview",
                                        image,
                                        egui::TextureOptions::LINEAR,
                                    ));
                                    self.preview_error = None;
                                }
                                Err(error) => self.preview_error = Some(error),
                            }
                            self.loaded_preview_seconds = Some(position as f64 / 1000.0);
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
            self.loaded_preview_seconds = None;
            self.selected_at = Some(Instant::now());
            if item.media_type == folder::MediaType::Video {
                self.start_playback(
                    path.clone(),
                    item.metadata.as_ref().is_none_or(|data| data.has_audio),
                    context,
                );
            }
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
        self.preview_request = Some((path.clone(), position));
        self.preview_error = None;
        let sender = self.worker_sender.clone();
        let context = context.clone();
        thread::spawn(move || {
            let result = load_preview_image(&path, item.media_type, position as f64 / 1000.0);
            let _ = sender.send(WorkerResult::Preview(path, position, result));
            context.request_repaint();
        });
    }

    fn start_playback(&mut self, path: PathBuf, has_audio: bool, context: &egui::Context) {
        self.stop_playback();
        self.preview_request = None;
        self.preview_error = None;
        let control = Arc::new(PlaybackControl::default());
        let thread_control = Arc::clone(&control);
        let (sender, receiver) = mpsc::sync_channel(2);
        let offset_seconds = self.preview_seconds;
        let proxy_size = ProxySize::for_preview_width(self.preview_available_width);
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
            )
        });
        self.playback = Some(PlaybackState { control, receiver });
        self.is_playing = true;
    }

    fn stop_playback(&mut self) {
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
            self.loaded_preview_seconds = Some(self.preview_seconds);
        }
    }
}

impl Drop for FolderApp {
    fn drop(&mut self) {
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

fn hardware_decoder_backend() -> Option<&'static str> {
    #[cfg(target_os = "macos")]
    {
        // VideoToolbox uses the Intel iGPU on Intel Macs and the media engine on Apple silicon.
        return Some("videotoolbox");
    }
    #[cfg(target_os = "windows")]
    {
        return Some("qsv");
    }
    #[cfg(target_os = "linux")]
    {
        return Some("vaapi");
    }
    #[allow(unreachable_code)]
    None
}

fn spawn_proxy_process(
    executable: &std::ffi::OsStr,
    path: &std::path::Path,
    offset_seconds: f64,
    filter: &str,
    hardware_backend: Option<&str>,
) -> std::io::Result<std::process::Child> {
    let mut command = std::process::Command::new(executable);
    command.args(["-hide_banner", "-loglevel", "error"]);
    if let Some(backend) = hardware_backend {
        command.args(["-hwaccel", backend]);
    }
    command
        // 预览省略环路滤波，并限制为 480p24 等级的解码输出。
        .args([
            "-threads",
            "4",
            "-skip_loop_filter",
            "all",
            "-skip_frame",
            "noref",
            "-ss",
        ])
        .arg(format!("{offset_seconds:.3}"))
        .args(["-re", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-an", "-sn", "-dn", "-vf"])
        .arg(filter)
        .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
}

fn run_proxy_decoder(
    path: PathBuf,
    offset_seconds: f64,
    has_audio: bool,
    proxy_size: ProxySize,
    control: Arc<PlaybackControl>,
    sender: SyncSender<PlaybackEvent>,
    context: egui::Context,
) {
    let executable = std::env::var_os("FOLDER_FFMPEG").unwrap_or_else(|| "ffmpeg".into());
    let filter = format!(
        "fps=24,scale={}:{}:force_original_aspect_ratio=decrease,pad={}:{}:(ow-iw)/2:(oh-ih)/2",
        proxy_size.width, proxy_size.height, proxy_size.width, proxy_size.height
    );
    let hardware_backend = hardware_decoder_backend();
    let mut child = match spawn_proxy_process(
        &executable,
        &path,
        offset_seconds,
        &filter,
        hardware_backend,
    ) {
        Ok(child) => child,
        Err(error) => {
            let _ = sender.try_send(PlaybackEvent::Error(format!("无法启动 FFmpeg：{error}")));
            context.request_repaint();
            return;
        }
    };

    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        return;
    };
    if let Ok(mut guard) = control.process.lock() {
        *guard = Some(child);
    }
    let frame_size = proxy_size.width * proxy_size.height * 4;
    let mut first_frame = vec![0_u8; frame_size];
    let mut first_frame_ready = stdout.read_exact(&mut first_frame).is_ok();
    if !first_frame_ready && hardware_backend.is_some() && !control.stop.load(Ordering::Relaxed) {
        drop(stdout);
        if let Ok(mut guard) = control.process.lock() {
            if let Some(mut failed_child) = guard.take() {
                let _ = failed_child.kill();
                let _ = failed_child.wait();
            }
        }
        match spawn_proxy_process(&executable, &path, offset_seconds, &filter, None) {
            Ok(mut software_child) => {
                stdout = match software_child.stdout.take() {
                    Some(stdout) => stdout,
                    None => return,
                };
                if let Ok(mut guard) = control.process.lock() {
                    *guard = Some(software_child);
                }
                let _ = sender.try_send(PlaybackEvent::Warning(
                    "硬件解码不可用，已切换软件解码".into(),
                ));
                first_frame_ready = stdout.read_exact(&mut first_frame).is_ok();
            }
            Err(error) => {
                let _ = sender.try_send(PlaybackEvent::Error(format!(
                    "硬件解码失败，软件解码也无法启动：{error}"
                )));
                context.request_repaint();
                return;
            }
        }
    }
    if first_frame_ready {
        if let Some(backend) = hardware_backend {
            let label = match backend {
                "videotoolbox" => "VideoToolbox",
                "qsv" => "Intel Quick Sync",
                "vaapi" => "VAAPI",
                _ => backend,
            };
            let _ = sender.try_send(PlaybackEvent::Warning(format!("硬件解码：{label}")));
        }
    }
    let mut frame_index = 0_u64;
    let mut first_pending = first_frame_ready;
    loop {
        if !control.wait_until_playing() {
            break;
        }
        let rgba = if first_pending {
            first_pending = false;
            std::mem::take(&mut first_frame)
        } else {
            let mut rgba = vec![0_u8; frame_size];
            if stdout.read_exact(&mut rgba).is_err() {
                break;
            }
            rgba
        };
        if !control.wait_until_playing() {
            break;
        }
        let frame = PlaybackEvent::Frame(PlaybackFrame {
            rgba,
            seconds: offset_seconds + frame_index as f64 / 24.0,
            size: proxy_size,
        });
        frame_index += 1;
        let audio_seconds = offset_seconds + (frame_index - 1) as f64 / 24.0;
        match sender.try_send(frame) {
            Ok(()) => {
                if has_audio {
                    if let Ok(paused) = control.paused.lock() {
                        if !*paused {
                            if let Ok(mut audio) = control.audio.lock() {
                                if audio.is_none() {
                                    let executable = std::env::var_os("FOLDER_FFPLAY")
                                        .unwrap_or_else(|| "ffplay".into());
                                    match std::process::Command::new(&executable)
                                        .args([
                                            "-hide_banner",
                                            "-loglevel",
                                            "error",
                                            "-nodisp",
                                            "-autoexit",
                                            "-vn",
                                            "-ss",
                                        ])
                                        .arg(format!("{audio_seconds:.3}"))
                                        .arg(&path)
                                        .stdout(std::process::Stdio::null())
                                        .stderr(std::process::Stdio::null())
                                        .spawn()
                                    {
                                        Ok(child) => *audio = Some(child),
                                        Err(error) => {
                                            let _ = sender.try_send(PlaybackEvent::Warning(
                                                format!("音频无法播放：{error}"),
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                context.request_repaint();
            }
            Err(mpsc::TrySendError::Full(_)) => {}
            Err(mpsc::TrySendError::Disconnected(_)) => {
                control.stop();
                break;
            }
        }
    }
    control.stop_audio();
    let child = control
        .process
        .lock()
        .ok()
        .and_then(|mut guard| guard.take());
    if let Some(mut child) = child {
        if let Ok(status) = child.wait() {
            if !status.success() && !control.stop.load(Ordering::Relaxed) {
                let _ = sender.try_send(PlaybackEvent::Error(format!("FFmpeg 解码失败：{status}")));
                context.request_repaint();
            }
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
) -> Result<egui::ColorImage, String> {
    let image = match media_type {
        folder::MediaType::Image => {
            image::open(path).map_err(|error| format!("图片无法读取：{error}"))?
        }
        folder::MediaType::Video => return extract_video_frame(path, seconds),
        folder::MediaType::Unknown => return Err("不支持预览此文件".to_string()),
    };
    let image = image.thumbnail(960, 540).to_rgba8();
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    ))
}

fn extract_video_frame(path: &std::path::Path, seconds: f64) -> Result<egui::ColorImage, String> {
    if let Some(backend) = hardware_decoder_backend() {
        match extract_video_frame_with_backend(path, seconds, Some(backend)) {
            Ok(image) => Ok(image),
            Err(hardware_error) => {
                extract_video_frame_with_backend(path, seconds, None).map_err(|software_error| {
                    format!("硬件解码失败：{hardware_error}；软件解码失败：{software_error}")
                })
            }
        }
    } else {
        extract_video_frame_with_backend(path, seconds, None)
    }
}

fn extract_video_frame_with_backend(
    path: &std::path::Path,
    seconds: f64,
    hardware_backend: Option<&str>,
) -> Result<egui::ColorImage, String> {
    let executable = std::env::var_os("FOLDER_FFMPEG").unwrap_or_else(|| "ffmpeg".into());
    let mut command = std::process::Command::new(&executable);
    command.args(["-hide_banner", "-loglevel", "error"]);
    if let Some(backend) = hardware_backend {
        command.args(["-hwaccel", backend]);
    }
    let output = command
        .arg("-ss")
        .arg(format!("{seconds:.3}"))
        .arg("-i")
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
            "scale=854:480:force_original_aspect_ratio=decrease,pad=854:480:(ow-iw)/2:(oh-ih)/2",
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
    if output.stdout.len() != 854 * 480 * 3 {
        return Err(format!(
            "FFmpeg 预览帧大小不正确：{} 字节",
            output.stdout.len()
        ));
    }
    Ok(egui::ColorImage::from_rgb([854, 480], &output.stdout))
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

fn status_icon(status: folder::MediaStatus) -> &'static str {
    match status {
        folder::MediaStatus::Ready => "●",
        folder::MediaStatus::ZeroSize => "!",
        folder::MediaStatus::Unsupported => "?",
        folder::MediaStatus::MissingDate => "!",
    }
}

fn status_color(status: folder::MediaStatus) -> egui::Color32 {
    match status {
        folder::MediaStatus::Ready => egui::Color32::from_rgb(50, 160, 80),
        folder::MediaStatus::ZeroSize
        | folder::MediaStatus::Unsupported
        | folder::MediaStatus::MissingDate => egui::Color32::from_rgb(210, 60, 60),
    }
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
mod playback_tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn ffmpeg_proxy_delivers_frames_in_order() {
        let executable = std::env::var_os("FOLDER_FFMPEG").unwrap_or_else(|| "ffmpeg".into());
        if std::process::Command::new(&executable)
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("folder-playback-{unique}.mp4"));
        let generation = std::process::Command::new(&executable)
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i"])
            .arg("testsrc2=duration=2:size=640x360:rate=30")
            .args(["-c:v", "mpeg4", "-y"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(generation.success());
        let preview = extract_video_frame(&path, 0.0).unwrap();
        assert_eq!(preview.size, [854, 480]);

        let control = Arc::new(PlaybackControl::default());
        let (sender, receiver) = mpsc::sync_channel(2);
        let worker_control = Arc::clone(&control);
        let worker_path = path.clone();
        let worker = thread::spawn(move || {
            run_proxy_decoder(
                worker_path,
                0.0,
                false,
                ProxySize {
                    width: 640,
                    height: 360,
                },
                worker_control,
                sender,
                egui::Context::default(),
            )
        });
        let mut times = Vec::new();
        for _ in 0..3 {
            match receiver.recv_timeout(Duration::from_secs(10)).unwrap() {
                PlaybackEvent::Frame(frame) => {
                    assert_eq!(frame.rgba.len(), 640 * 360 * 4);
                    assert_eq!(
                        frame.size,
                        ProxySize {
                            width: 640,
                            height: 360
                        }
                    );
                    times.push(frame.seconds);
                }
                PlaybackEvent::Error(error) => panic!("{error}"),
                PlaybackEvent::Warning(message) => panic!("{message}"),
            }
        }
        assert!(times[0] < times[1] && times[1] < times[2]);
        let original_process = control.process.lock().unwrap().as_ref().unwrap().id();
        control.pause();
        thread::sleep(Duration::from_millis(100));
        while receiver.try_recv().is_ok() {}
        assert!(matches!(
            receiver.recv_timeout(Duration::from_millis(150)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        control.resume();
        let resumed = receiver.recv_timeout(Duration::from_secs(5)).unwrap();
        match resumed {
            PlaybackEvent::Frame(frame) => assert!(frame.seconds > times[2]),
            PlaybackEvent::Error(error) => panic!("{error}"),
            PlaybackEvent::Warning(message) => panic!("{message}"),
        }
        assert_eq!(
            control.process.lock().unwrap().as_ref().unwrap().id(),
            original_process
        );
        control.stop();
        drop(receiver);
        worker.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn proxy_size_tracks_preview_width() {
        assert_eq!(ProxySize::for_preview_width(500.0).height, 360);
        assert_eq!(ProxySize::for_preview_width(800.0).height, 480);
        assert_eq!(ProxySize::for_preview_width(1200.0).height, 720);
    }
}
