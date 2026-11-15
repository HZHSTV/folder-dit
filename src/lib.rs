use std::collections::hash_map::DefaultHasher;
use std::env;
use std::fs::{self, File, OpenOptions};
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::process::Command;
use std::process::Stdio;
use std::time::SystemTime;

pub mod appearance;
pub mod file_ops;
pub mod idle_proxy;
pub mod media_identity;
pub mod media_tools;
pub mod media_tree;
pub mod preferences;
pub mod preset;
pub mod project_storage;
pub mod proxy;
pub mod proxy_encoder;
mod proxy_process;
pub mod system_idle;
pub mod tagging;
pub mod video_decode;
pub mod video_export;
pub mod video_map;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppConfig {
    pub directory: PathBuf,
}

impl AppConfig {
    pub fn default_path() -> Result<PathBuf, String> {
        if let Some(path) = env::var_os("FOLDER_PROJECT_REGISTRY") {
            return project_registry_override(&path);
        }
        let home = env::var_os("HOME")
            .or_else(|| env::var_os("USERPROFILE"))
            .ok_or_else(|| "无法确定用户主目录".to_string())?;
        Ok(PathBuf::from(home).join(".folder").join("projects.tsv"))
    }
}

/// An explicit registry path supports isolated app sessions without changing
/// the process home directory or touching the user's normal recent projects.
fn project_registry_override(value: &std::ffi::OsStr) -> Result<PathBuf, String> {
    let path = PathBuf::from(value);
    if !path.is_absolute() || path.file_name().is_none() {
        return Err("FOLDER_PROJECT_REGISTRY 必须是最近项目列表文件的绝对路径".into());
    }
    Ok(path)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub root: PathBuf,
}

#[derive(Debug, Clone)]
pub struct ProjectRegistry {
    path: PathBuf,
    projects: Vec<Project>,
}

impl ProjectRegistry {
    pub fn load(path: PathBuf) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self {
                path,
                projects: Vec::new(),
            });
        }

        let file = File::open(&path).map_err(|error| format!("无法打开项目配置：{error}"))?;
        let mut projects = Vec::new();
        for (line_number, line) in BufReader::new(file).lines().enumerate() {
            let line = line.map_err(|error| format!("无法读取项目配置：{error}"))?;
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let fields: Vec<&str> = line.splitn(3, '\t').collect();
            if fields.len() != 3 {
                return Err(format!("项目配置第 {} 行格式无效", line_number + 1));
            }
            projects.push(Project {
                id: fields[0].to_string(),
                name: fields[1].to_string(),
                root: PathBuf::from(fields[2]),
            });
        }
        Ok(Self { path, projects })
    }

    pub fn register(&mut self, root: &Path) -> Result<Project, String> {
        if let Some(project) = self.projects.iter().find(|project| project.root == root) {
            return Ok(project.clone());
        }

        let name = root
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("未命名项目")
            .to_string();
        let project = Project {
            id: project_id(root),
            name,
            root: root.to_path_buf(),
        };
        self.projects.push(project.clone());
        Ok(project)
    }

    pub fn save(&self) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|error| format!("无法创建配置目录：{error}"))?;
        }
        let temporary = self.path.with_extension("tmp");
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&temporary)
            .map_err(|error| format!("无法写入临时项目配置：{error}"))?;
        writeln!(file, "# Folder DIT projects; id\\tname\\troot")
            .map_err(|error| format!("无法写入项目配置：{error}"))?;
        for project in &self.projects {
            if project.name.contains('\t') || project.root.to_string_lossy().contains('\t') {
                return Err("项目名称或路径不能包含制表符".to_string());
            }
            writeln!(
                file,
                "{}\t{}\t{}",
                project.id,
                project.name,
                project.root.display()
            )
            .map_err(|error| format!("无法写入项目配置：{error}"))?;
        }
        file.sync_all()
            .map_err(|error| format!("无法同步项目配置：{error}"))?;
        fs::rename(&temporary, &self.path).map_err(|error| format!("无法替换项目配置：{error}"))
    }

    pub fn projects(&self) -> &[Project] {
        &self.projects
    }
}

fn project_id(root: &Path) -> String {
    let mut hasher = DefaultHasher::new();
    root.hash(&mut hasher);
    format!("project-{:016x}", hasher.finish())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaType {
    Image,
    Video,
    Unknown,
}

impl MediaType {
    pub fn label(self) -> &'static str {
        match self {
            Self::Image => "图片",
            Self::Video => "视频",
            Self::Unknown => "其他",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaStatus {
    Ready,
    ZeroSize,
    Unsupported,
    MissingDate,
}

impl MediaStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ready => "Ready",
            Self::ZeroSize => "0 KB",
            Self::Unsupported => "不支持",
            Self::MissingDate => "无日期",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaMetadata {
    pub duration_seconds: Option<f64>,
    pub frame_rate: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub has_audio: bool,
    pub capture_time: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeError {
    NotInstalled(String),
    CommandFailed(String),
    InvalidOutput(String),
}

impl std::fmt::Display for ProbeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotInstalled(message)
            | Self::CommandFailed(message)
            | Self::InvalidOutput(message) => formatter.write_str(message),
        }
    }
}

pub fn probe_media(path: &Path) -> Result<MediaMetadata, ProbeError> {
    let executable = crate::media_tools::executable("ffprobe");
    let output = crate::media_tools::command(&executable)
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration:format_tags=creation_time:stream=codec_type,codec_name,width,height,avg_frame_rate,r_frame_rate",
            "-of",
            "default=noprint_wrappers=1:nokey=0",
        ])
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| ProbeError::NotInstalled(format!("无法启动 ffprobe：{error}")))?;

    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(ProbeError::CommandFailed(if error.is_empty() {
            format!("ffprobe 退出码：{}", output.status)
        } else {
            error
        }));
    }

    parse_probe_output(&String::from_utf8_lossy(&output.stdout))
}

fn parse_probe_output(output: &str) -> Result<MediaMetadata, ProbeError> {
    let mut metadata = MediaMetadata {
        duration_seconds: None,
        frame_rate: None,
        width: None,
        height: None,
        video_codec: None,
        audio_codec: None,
        has_audio: false,
        capture_time: None,
    };
    let mut current_stream: Option<String> = None;
    let mut current_codec: Option<String> = None;
    let mut average_frame_rate = None;
    let mut nominal_frame_rate = None;

    for line in output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key {
            "duration" => metadata.duration_seconds = value.parse::<f64>().ok(),
            "TAG:creation_time" => metadata.capture_time = Some(value.to_string()),
            "codec_type" => {
                if current_stream.is_some() && current_codec.is_some() {
                    assign_stream_codec(&mut metadata, &current_stream, &current_codec);
                    assign_stream_frame_rate(
                        &mut metadata,
                        &current_stream,
                        average_frame_rate.take(),
                        nominal_frame_rate.take(),
                    );
                    current_codec = None;
                }
                current_stream = Some(value.to_string());
                if value == "audio" {
                    metadata.has_audio = true;
                }
            }
            "codec_name" => {
                if current_stream.is_some() && current_codec.is_some() {
                    assign_stream_codec(&mut metadata, &current_stream, &current_codec);
                    assign_stream_frame_rate(
                        &mut metadata,
                        &current_stream,
                        average_frame_rate.take(),
                        nominal_frame_rate.take(),
                    );
                    current_stream = None;
                }
                current_codec = Some(value.to_string());
            }
            "width" => metadata.width = value.parse::<u32>().ok(),
            "height" => metadata.height = value.parse::<u32>().ok(),
            "avg_frame_rate" => average_frame_rate = parse_frame_rate(value),
            "r_frame_rate" => nominal_frame_rate = parse_frame_rate(value),
            _ => {}
        }
    }

    assign_stream_codec(&mut metadata, &current_stream, &current_codec);
    assign_stream_frame_rate(
        &mut metadata,
        &current_stream,
        average_frame_rate,
        nominal_frame_rate,
    );

    if metadata.video_codec.is_none() && metadata.width.is_none() && metadata.height.is_none() {
        return Err(ProbeError::InvalidOutput(
            "ffprobe 没有返回可识别的视频流信息".to_string(),
        ));
    }
    Ok(metadata)
}

fn parse_frame_rate(value: &str) -> Option<f64> {
    let (numerator, denominator) = value.split_once('/')?;
    let numerator = numerator.trim().parse::<f64>().ok()?;
    let denominator = denominator.trim().parse::<f64>().ok()?;
    if !numerator.is_finite() || !denominator.is_finite() || numerator <= 0.0 || denominator <= 0.0
    {
        return None;
    }
    let rate = numerator / denominator;
    (rate.is_finite() && rate > 0.0).then_some(rate)
}

fn assign_stream_frame_rate(
    metadata: &mut MediaMetadata,
    stream_type: &Option<String>,
    average: Option<f64>,
    nominal: Option<f64>,
) {
    if stream_type.as_deref() == Some("video") {
        metadata.frame_rate = average.or(nominal);
    }
}

fn assign_stream_codec(
    metadata: &mut MediaMetadata,
    stream_type: &Option<String>,
    codec: &Option<String>,
) {
    match (stream_type.as_deref(), codec.as_deref()) {
        (Some("video"), Some(codec)) => metadata.video_codec = Some(codec.to_string()),
        (Some("audio"), Some(codec)) => {
            metadata.audio_codec = Some(codec.to_string());
            metadata.has_audio = true;
        }
        _ => {}
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaItem {
    pub relative_path: PathBuf,
    pub absolute_path: PathBuf,
    pub media_type: MediaType,
    pub status: MediaStatus,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub metadata: Option<MediaMetadata>,
    pub probe_error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ScanOptions {
    pub recursive: bool,
    pub include_unknown: bool,
    pub probe_video: bool,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            recursive: true,
            include_unknown: true,
            probe_video: true,
        }
    }
}

#[derive(Debug, Default)]
pub struct ScanReport {
    pub items: Vec<MediaItem>,
    pub warnings: Vec<String>,
}

pub struct MediaScanner {
    options: ScanOptions,
}

impl MediaScanner {
    pub fn new(options: ScanOptions) -> Self {
        Self { options }
    }

    pub fn scan(&self, root: &Path) -> Result<ScanReport, String> {
        if !root.is_dir() {
            return Err(format!("项目目录不存在或不可读：{}", root.display()));
        }

        let mut report = ScanReport::default();
        let excluded = match preferences::ProjectConfig::load(root) {
            Ok(config) => config
                .resolved_proxy_directory(root)
                .and_then(|path| path.canonicalize().ok()),
            Err(error) => {
                report.warnings.push(error);
                None
            }
        };
        self.scan_directory(root, root, excluded.as_deref(), &mut report)?;
        report.items.sort_by(|left, right| {
            status_rank(left.status)
                .cmp(&status_rank(right.status))
                .then_with(|| left.modified.cmp(&right.modified))
                .then_with(|| left.relative_path.cmp(&right.relative_path))
        });
        Ok(report)
    }

    fn scan_directory(
        &self,
        root: &Path,
        directory: &Path,
        excluded: Option<&Path>,
        report: &mut ScanReport,
    ) -> Result<(), String> {
        let entries = fs::read_dir(directory)
            .map_err(|error| format!("无法读取目录 {}：{error}", directory.display()))?;

        for entry in entries {
            let entry = match entry {
                Ok(value) => value,
                Err(error) => {
                    report.warnings.push(format!(
                        "无法读取 {} 中的目录项：{error}",
                        directory.display()
                    ));
                    continue;
                }
            };
            let path = entry.path();
            let temporary_export = entry.file_name().to_str().is_some_and(|name| {
                name.starts_with(".folder-dit-export-") && name.ends_with(".tmp.mp4")
            });
            let temporary_copy = entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(".folder-fastcopy-"));
            let temporary_encoder = entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(".folder-encoder-"));
            let temporary_preset = entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(".folder-preset-") && name.ends_with(".tmp"));
            // Reserved application artifacts must never become source media.
            if entry.file_name() == ".dit-folder"
                || entry.file_name() == ".folder-dit-proxies"
                || entry.file_name() == "dit-config.json"
                || temporary_export
                || temporary_copy
                || temporary_encoder
                || temporary_preset
            {
                continue;
            }
            let metadata = match entry.metadata() {
                Ok(value) => value,
                Err(error) => {
                    report
                        .warnings
                        .push(format!("无法读取 {} 的属性：{error}", path.display()));
                    continue;
                }
            };

            if metadata.is_dir() && self.options.recursive {
                if excluded
                    .is_some_and(|excluded| path.canonicalize().is_ok_and(|path| path == excluded))
                {
                    continue;
                }
                self.scan_directory(root, &path, excluded, report)?;
                continue;
            }
            if !metadata.is_file() {
                continue;
            }

            let media_type = media_type_for(&path);
            if media_type == MediaType::Unknown && !self.options.include_unknown {
                continue;
            }
            let relative_path = path
                .strip_prefix(root)
                .map(Path::to_path_buf)
                .unwrap_or_else(|_| path.clone());
            let modified = metadata.modified().ok();
            let (media_metadata, probe_error) =
                if media_type == MediaType::Video && self.options.probe_video {
                    match probe_media(&path) {
                        Ok(metadata) => (Some(metadata), None),
                        Err(error) => (None, Some(error.to_string())),
                    }
                } else {
                    (None, None)
                };
            let status = if metadata.len() == 0 {
                MediaStatus::ZeroSize
            } else if media_type == MediaType::Unknown {
                MediaStatus::Unsupported
            } else if modified.is_none() {
                MediaStatus::MissingDate
            } else {
                MediaStatus::Ready
            };

            report.items.push(MediaItem {
                relative_path,
                absolute_path: path,
                media_type,
                status,
                size: metadata.len(),
                modified,
                metadata: media_metadata,
                probe_error,
            });
        }
        Ok(())
    }
}

fn status_rank(status: MediaStatus) -> u8 {
    match status {
        MediaStatus::ZeroSize => 0,
        MediaStatus::Unsupported => 1,
        MediaStatus::MissingDate => 2,
        MediaStatus::Ready => 3,
    }
}

fn media_type_for(path: &Path) -> MediaType {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase());
    match extension.as_deref() {
        Some("jpg" | "jpeg" | "png" | "gif" | "bmp" | "tif" | "tiff" | "webp" | "heic") => {
            MediaType::Image
        }
        Some(
            "mov" | "mp4" | "m4v" | "avi" | "mkv" | "webm" | "mts" | "m2ts" | "mpeg" | "mpg"
            | "wmv",
        ) => MediaType::Video,
        _ => MediaType::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn project_registry_override_requires_an_absolute_file_path() {
        for value in ["", "relative/projects.tsv", ".", ".."] {
            assert!(super::project_registry_override(std::ffi::OsStr::new(value)).is_err());
        }
        let path = std::env::temp_dir().join("folder-isolated-registry/projects.tsv");
        assert_eq!(
            super::project_registry_override(path.as_os_str()).unwrap(),
            path
        );
        // A rooted directory by itself cannot be a registry filename.
        let root = path.ancestors().last().unwrap();
        assert!(super::project_registry_override(root.as_os_str()).is_err());
    }

    fn temporary_directory() -> PathBuf {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = env::temp_dir().join(format!("folder-dit-test-{suffix}"));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn scanner_excludes_config_and_proxy_directories() {
        let root = temporary_directory();
        fs::write(root.join("source.jpg"), b"image").unwrap();
        fs::write(root.join(".folder-dit-export-fixture.tmp.mp4"), b"partial").unwrap();
        for directory in [
            ".folder-dit-proxies",
            ".dit-folder",
            ".folder-fastcopy-interrupted",
            "custom cache",
        ] {
            fs::create_dir(root.join(directory)).unwrap();
            fs::write(root.join(directory).join("proxy.mp4"), b"proxy").unwrap();
        }
        let mut config = preferences::ProjectConfig::default();
        config.proxy.directory = Some(PathBuf::from("custom cache"));
        config.save(&root).unwrap();
        let report = MediaScanner::new(ScanOptions {
            probe_video: false,
            ..ScanOptions::default()
        })
        .scan(&root)
        .unwrap();
        assert_eq!(report.items.len(), 1);
        assert_eq!(report.items[0].relative_path, PathBuf::from("source.jpg"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn scanner_excludes_encoder_and_preset_staging_files_in_both_scanner_modes() {
        let root = temporary_directory();
        let nested = root.join("exports");
        fs::create_dir(&nested).unwrap();
        for directory in [&root, &nested] {
            fs::write(directory.join("source.mp4"), b"video").unwrap();
            fs::write(directory.join("notes.txt"), b"notes").unwrap();
            fs::write(
                directory.join(".folder-preset-interrupted.tmp"),
                b"{\"rules\":[",
            )
            .unwrap();
            for extension in ["ts", "progress", "stderr"] {
                fs::write(
                    directory.join(format!(".folder-encoder-fixture.{extension}")),
                    b"unfinished encoder output",
                )
                .unwrap();
            }
        }

        for include_unknown in [false, true] {
            let report = MediaScanner::new(ScanOptions {
                include_unknown,
                probe_video: false,
                ..ScanOptions::default()
            })
            .scan(&root)
            .unwrap();
            let mut paths: Vec<_> = report
                .items
                .into_iter()
                .map(|item| item.relative_path)
                .collect();
            paths.sort();
            let mut expected = vec![
                PathBuf::from("source.mp4"),
                PathBuf::from("exports/source.mp4"),
            ];
            if include_unknown {
                expected.extend([
                    PathBuf::from("notes.txt"),
                    PathBuf::from("exports/notes.txt"),
                ]);
            }
            expected.sort();
            assert_eq!(paths, expected, "include_unknown = {include_unknown}");
            assert!(report.warnings.is_empty());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn detects_and_sorts_media_states() {
        let root = temporary_directory();
        fs::write(root.join("ready.jpg"), b"image").unwrap();
        File::create(root.join("empty.mov")).unwrap();
        fs::write(root.join("notes.txt"), b"text").unwrap();

        let report = MediaScanner::new(ScanOptions::default())
            .scan(&root)
            .unwrap();
        assert_eq!(report.items.len(), 3);
        assert_eq!(report.items[0].status, MediaStatus::ZeroSize);
        assert_eq!(report.items[1].status, MediaStatus::Unsupported);
        assert_eq!(report.items[2].status, MediaStatus::Ready);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn registry_round_trips_projects() {
        let root = temporary_directory();
        let config = root.join("config").join("projects.tsv");
        let project_root = root.join("project");
        fs::create_dir_all(&project_root).unwrap();

        let mut registry = ProjectRegistry::load(config.clone()).unwrap();
        let created = registry.register(&project_root).unwrap();
        registry.save().unwrap();
        let loaded = ProjectRegistry::load(config).unwrap();
        assert_eq!(loaded.projects(), &[created]);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn fast_scan_lists_video_without_waiting_for_probe() {
        let root = temporary_directory();
        fs::write(root.join("unfinished.mp4"), b"still copying").unwrap();
        let report = MediaScanner::new(ScanOptions {
            probe_video: false,
            ..ScanOptions::default()
        })
        .scan(&root)
        .unwrap();
        assert_eq!(report.items.len(), 1);
        assert_eq!(report.items[0].media_type, MediaType::Video);
        assert!(report.items[0].metadata.is_none());
        assert!(report.items[0].probe_error.is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn parses_ffprobe_output() {
        let output = "duration=12.500000\nTAG:creation_time=2026-10-13T12:34:56Z\ncodec_type=video\ncodec_name=h264\nwidth=1920\nheight=1080\ncodec_type=audio\ncodec_name=aac\n";
        let metadata = parse_probe_output(output).unwrap();
        assert_eq!(metadata.duration_seconds, Some(12.5));
        assert_eq!(metadata.width, Some(1920));
        assert_eq!(metadata.height, Some(1080));
        assert_eq!(metadata.video_codec.as_deref(), Some("h264"));
        assert_eq!(metadata.audio_codec.as_deref(), Some("aac"));
        assert!(metadata.has_audio);
        assert_eq!(metadata.frame_rate, None);
        assert_eq!(
            metadata.capture_time.as_deref(),
            Some("2026-10-13T12:34:56Z")
        );
    }

    #[test]
    fn frame_rate_requires_a_positive_finite_rational() {
        for (value, expected) in [
            ("24/1", 24.0),
            ("30000/1001", 30000.0 / 1001.0),
            (" 24000 / 1001 ", 24000.0 / 1001.0),
        ] {
            assert_eq!(parse_frame_rate(value), Some(expected), "{value}");
        }
        for value in [
            "",
            "N/A",
            "24",
            "0/0",
            "0/1",
            "1/0",
            "-24/1",
            "24/-1",
            "-24/-1",
            "NaN/1",
            "inf/1",
            "24/inf",
            "24/NaN",
            "1e308/1e-308",
            "1e-308/1e308",
            "24/1/2",
            "24/",
            "/1",
        ] {
            assert_eq!(parse_frame_rate(value), None, "{value}");
        }
    }

    #[test]
    fn frame_rate_prefers_average_and_ignores_audio_stream_values() {
        for fields in [
            "r_frame_rate=30/1\navg_frame_rate=30000/1001",
            "avg_frame_rate=30000/1001\nr_frame_rate=30/1",
        ] {
            // ffprobe emits codec_name before codec_type, unlike some saved fixtures.
            let output = format!(
                "codec_name=h264\ncodec_type=video\nwidth=1920\nheight=1080\n{fields}\n\
                 codec_name=aac\ncodec_type=audio\nr_frame_rate=0/0\navg_frame_rate=0/0\n"
            );
            let metadata = parse_probe_output(&output).unwrap();
            assert_eq!(metadata.frame_rate, Some(30000.0 / 1001.0));
            assert!(metadata.has_audio);
        }
    }

    #[test]
    fn frame_rate_falls_back_to_nominal_without_inventing_unknown_values() {
        for average in ["", "avg_frame_rate=0/0\n", "avg_frame_rate=NaN/1\n"] {
            let output =
                format!("codec_type=video\ncodec_name=h264\n{average}r_frame_rate=24000/1001\n");
            assert_eq!(
                parse_probe_output(&output).unwrap().frame_rate,
                Some(24000.0 / 1001.0)
            );
        }
        for rates in [
            "",
            "avg_frame_rate=0/0\nr_frame_rate=0/0",
            "avg_frame_rate=0/1",
        ] {
            let output = format!("codec_type=video\ncodec_name=h264\n{rates}\n");
            assert_eq!(parse_probe_output(&output).unwrap().frame_rate, None);
        }
        // A later video stream must not inherit an unrelated stream's rate.
        let output = "codec_name=h264\ncodec_type=video\navg_frame_rate=24/1\n\
                      codec_name=mjpeg\ncodec_type=video\navg_frame_rate=0/0\nr_frame_rate=0/0\n";
        assert_eq!(parse_probe_output(output).unwrap().frame_rate, None);
    }

    #[test]
    fn frame_rate_is_probed_from_the_source_video() {
        for name in ["ffmpeg", "ffprobe"] {
            if !Command::new(crate::media_tools::executable(name))
                .arg("-version")
                .output()
                .is_ok_and(|output| output.status.success())
            {
                eprintln!("skipping source frame-rate probe: {name} is unavailable");
                return;
            }
        }
        let root = temporary_directory();
        let source = root.join("fractional-rate.mp4");
        let output = Command::new(crate::media_tools::executable("ffmpeg"))
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=s=16x16:r=30000/1001",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=8000:cl=mono",
                "-t",
                "0.25",
                "-c:v",
                "mpeg4",
                "-c:a",
                "aac",
            ])
            .arg(&source)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "fixture creation failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let metadata = probe_media(&source).unwrap();
        fs::remove_dir_all(root).unwrap();
        assert_eq!(metadata.width, Some(16));
        assert_eq!(metadata.height, Some(16));
        assert!(metadata.has_audio);
        assert!((metadata.frame_rate.unwrap() - 30000.0 / 1001.0).abs() < 1e-8);
    }
}
