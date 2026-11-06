use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const CONFIG_FILENAME: &str = "config.json";
const LEGACY_CONFIG_FILENAME: &str = "dit-config.json";
pub const DEFAULT_IDLE_SECONDS: u64 = 15;
pub const MIN_IDLE_SECONDS: u64 = 5;
pub const MAX_IDLE_SECONDS: u64 = 3600;
static TEMPORARY_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectConfig {
    pub version: u32,
    pub autoplay: bool,
    pub playback_speed: PlaybackSpeed,
    pub playback_mode: PlaybackMode,
    pub file_view: FileView,
    pub copy_verify_hash: bool,
    pub video: VideoPreferences,
    pub proxy: ProxyPreferences,
}

impl Default for ProjectConfig {
    fn default() -> Self {
        Self {
            version: 1,
            autoplay: true,
            playback_speed: PlaybackSpeed::default(),
            playback_mode: PlaybackMode::default(),
            file_view: FileView::default(),
            copy_verify_hash: true,
            video: VideoPreferences::default(),
            proxy: ProxyPreferences::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackMode {
    #[default]
    Clip,
    SourceTape,
}

/// Validated playback speeds, represented as percentages internally so project
/// settings retain exact equality and invalid/NaN values cannot reach timers.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(try_from = "f64", into = "f64")]
pub struct PlaybackSpeed(u16);

impl Default for PlaybackSpeed {
    fn default() -> Self {
        Self(100)
    }
}

impl PlaybackSpeed {
    pub fn multiplier(self) -> f64 {
        f64::from(self.0) / 100.0
    }
}

impl TryFrom<f64> for PlaybackSpeed {
    type Error = String;

    fn try_from(value: f64) -> Result<Self, Self::Error> {
        [25, 50, 75, 100, 125, 150, 200, 400]
            .into_iter()
            .find(|percent| f64::from(*percent) / 100.0 == value)
            .map(Self)
            .ok_or_else(|| "播放速度必须为 0.25、0.5、0.75、1、1.25、1.5、2 或 4 倍".into())
    }
}

impl From<PlaybackSpeed> for f64 {
    fn from(value: PlaybackSpeed) -> Self {
        value.multiplier()
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileView {
    #[default]
    Tree,
    List,
}

/// Hardware means prefer hardware, with software fallback for unsupported
/// sources, unavailable drivers, and busy devices.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AccelerationMode {
    Software,
    Hardware,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Hash, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct VideoPreferences {
    pub decode: AccelerationMode,
    pub encode: AccelerationMode,
}

impl Default for VideoPreferences {
    fn default() -> Self {
        Self {
            decode: if cfg!(target_os = "macos") {
                AccelerationMode::Hardware
            } else {
                AccelerationMode::Software
            },
            encode: AccelerationMode::Hardware,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProxyPreferences {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directory: Option<PathBuf>,
    pub idle_render: bool,
    pub idle_seconds: u64,
    pub hardware_decode: bool,
}

impl Default for ProxyPreferences {
    fn default() -> Self {
        Self {
            directory: None,
            idle_render: true,
            idle_seconds: DEFAULT_IDLE_SECONDS,
            hardware_decode: cfg!(target_os = "macos"),
        }
    }
}

impl ProjectConfig {
    pub fn path(project_root: &Path) -> PathBuf {
        project_root.join(".dit-folder").join(CONFIG_FILENAME)
    }

    /// Read project settings without creating or migrating any files.
    pub fn load(project_root: &Path) -> Result<Self, String> {
        let path = Self::path(project_root);
        let contents = match fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                match fs::read_to_string(project_root.join(LEGACY_CONFIG_FILENAME)) {
                    Ok(contents) => contents,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        return Ok(Self::default());
                    }
                    Err(error) => return Err(format!("无法读取旧项目配置：{error}")),
                }
            }
            Err(error) => return Err(format!("无法读取 {CONFIG_FILENAME}：{error}")),
        };
        Self::from_contents(&contents, project_root)
    }

    /// Move the old root-level config only after validating and publishing its
    /// replacement. An existing local config is authoritative and never replaced.
    pub fn migrate_legacy(project_root: &Path) -> Result<Self, String> {
        let destination = Self::path(project_root);
        if destination
            .try_exists()
            .map_err(|error| error.to_string())?
        {
            return Self::load(project_root);
        }
        let source = project_root.join(LEGACY_CONFIG_FILENAME);
        let original = match fs::read(&source) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(format!("无法读取旧项目配置：{error}")),
        };
        let contents = std::str::from_utf8(&original)
            .map_err(|error| format!("旧项目配置不是有效 UTF-8：{error}"))?;
        let config = Self::from_contents(contents, project_root)?;
        let backups = project_root.join(".dit-folder").join("backups");
        fs::create_dir_all(&backups).map_err(|error| format!("无法创建配置备份目录：{error}"))?;
        let backup = unique_backup_path(&backups);
        write_new_synced(&backup, &original)?;
        // Verify the actual recovery copy, not just the in-memory source bytes.
        if fs::read(&backup).map_err(|error| error.to_string())? != original {
            return Err("旧项目配置备份校验失败，原配置已保留".into());
        }
        sync_directory(&backups)?;
        let serialized = config.serialized()?;
        match save_atomically(&destination, &serialized, false) {
            Ok(()) => {}
            Err(error) if destination.exists() => {
                // A concurrent opener published first. Keep the legacy file and
                // use the new authoritative config if it is valid.
                return Self::load(project_root)
                    .map_err(|load_error| format!("{error}；{load_error}"));
            }
            Err(error) => return Err(error),
        }
        let published = Self::load(project_root)?;
        if published != config {
            return Err("迁移后的项目配置与原配置不一致，原配置已保留".into());
        }
        sync_directory(destination.parent().ok_or("项目配置目录无效")?)?;
        sync_directory(project_root)?;
        // Preserve a concurrently edited legacy file instead of deleting it.
        if fs::read(&source).map_err(|error| error.to_string())? == original {
            fs::remove_file(&source)
                .map_err(|error| format!("新配置已保存，但无法移除已备份的旧配置：{error}"))?;
        }
        Ok(published)
    }

    fn from_contents(contents: &str, project_root: &Path) -> Result<Self, String> {
        let shape: serde_json::Value = serde_json::from_str(contents)
            .map_err(|error| format!("{CONFIG_FILENAME} 格式无效：{error}"))?;
        if !shape.is_object() || shape.get("proxy").is_some_and(|proxy| !proxy.is_object()) {
            return Err(format!("{CONFIG_FILENAME} 及 proxy 设置必须是 JSON 对象"));
        }
        let mut config: Self = serde_json::from_str(contents)
            .map_err(|error| format!("{CONFIG_FILENAME} 格式无效：{error}"))?;
        // Preserve the macOS checkbox introduced before the separate mode
        // selectors. Explicit new video settings take precedence.
        if shape.get("video").is_none()
            && let Some(enabled) = shape
                .get("proxy")
                .and_then(|proxy| proxy.get("hardware_decode"))
                .and_then(serde_json::Value::as_bool)
        {
            config.video.decode = if enabled {
                AccelerationMode::Hardware
            } else {
                AccelerationMode::Software
            };
        }
        config.validate(project_root)?;
        Ok(config)
    }

    pub fn save(&self, project_root: &Path) -> Result<(), String> {
        self.validate(project_root)?;
        Self::migrate_legacy(project_root)?;
        save_atomically(&Self::path(project_root), &self.serialized()?, true)
    }

    fn serialized(&self) -> Result<String, String> {
        let mut contents = serde_json::to_string_pretty(self)
            .map_err(|error| format!("无法序列化 {CONFIG_FILENAME}：{error}"))?;
        contents.push('\n');
        Ok(contents)
    }

    pub fn resolved_proxy_directory(&self, project_root: &Path) -> Option<PathBuf> {
        self.proxy.directory.as_ref().map(|directory| {
            if directory.is_absolute() {
                directory.clone()
            } else {
                project_root.join(directory)
            }
        })
    }

    fn validate(&self, project_root: &Path) -> Result<(), String> {
        if self.version != 1 {
            return Err(format!(
                "{CONFIG_FILENAME} 版本 {} 不受支持；当前支持版本 1",
                self.version
            ));
        }
        validate_idle_seconds(self.proxy.idle_seconds)?;
        if let Some(directory) = &self.proxy.directory {
            let directory = directory
                .to_str()
                .ok_or_else(|| "代理目录路径必须是有效的 UTF-8 文本".to_string())?;
            if directory.trim().is_empty() || directory.chars().any(char::is_control) {
                return Err("代理目录路径不能为空或包含控制字符".to_string());
            }
            let project = normalized_location(project_root)?;
            let configured = self
                .resolved_proxy_directory(project_root)
                .ok_or_else(|| "代理目录路径无效".to_string())?;
            let directory = normalized_location(&configured)?;
            if project.starts_with(&directory) {
                return Err("代理目录不能是项目目录本身或项目的上级目录".to_string());
            }
        }
        Ok(())
    }
}

pub fn validate_idle_seconds(seconds: u64) -> Result<(), String> {
    if !(MIN_IDLE_SECONDS..=MAX_IDLE_SECONDS).contains(&seconds) {
        return Err("后台准备延迟必须为 5 到 3600 秒的整数".into());
    }
    Ok(())
}

fn normalized_location(path: &Path) -> Result<PathBuf, String> {
    use std::path::Component;

    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| format!("无法确定当前目录：{error}"))?
            .join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(name) => {
                normalized.push(name);
                // Resolve existing parents before handling any subsequent `..`.
                match fs::canonicalize(&normalized) {
                    Ok(canonical) => normalized = canonical,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(format!("无法解析代理目录路径：{error}")),
                }
            }
            _ => normalized.push(component.as_os_str()),
        }
    }
    Ok(normalized)
}

fn unique_backup_path(directory: &Path) -> PathBuf {
    loop {
        let path = directory.join(format!(
            "dit-config-{}-{}.json",
            std::process::id(),
            TEMPORARY_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        if !path.exists() {
            return path;
        }
    }
}

fn write_new_synced(path: &Path, contents: &[u8]) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| format!("无法创建配置备份：{error}"))?;
    file.write_all(contents)
        .and_then(|()| file.sync_all())
        .map_err(|error| format!("无法写入配置备份：{error}"))
}

fn save_atomically(path: &Path, contents: &str, replace: bool) -> Result<(), String> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).map_err(|error| format!("无法创建项目配置目录：{error}"))?;
    }
    let filename = path
        .file_name()
        .ok_or_else(|| "项目配置路径缺少文件名".to_string())?;
    let mut temporary_name = filename.to_os_string();
    temporary_name.push(format!(
        ".{}.{}.tmp",
        std::process::id(),
        TEMPORARY_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let temporary = path.with_file_name(temporary_name);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|error| format!("无法创建临时项目配置：{error}"))?;
    let result = (|| {
        file.write_all(contents.as_bytes())
            .map_err(|error| format!("无法写入项目配置：{error}"))?;
        file.sync_all()
            .map_err(|error| format!("无法同步项目配置：{error}"))?;
        drop(file);
        if replace {
            fs::rename(&temporary, path).map_err(|error| format!("无法替换项目配置：{error}"))
        } else {
            // Publish a complete file while atomically refusing an existing
            // destination, including on macOS volumes without hard links.
            crate::file_ops::publish_file_without_overwrite(&temporary, path)
                .map_err(|error| format!("无法发布迁移后的项目配置：{error}"))?;
            let _ = fs::remove_file(&temporary);
            Ok(())
        }
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn sync_directory(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| format!("无法同步配置目录：{error}"))?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let directory = std::env::temp_dir().join(format!(
                "folder-config-{}-{unique}-{}",
                std::process::id(),
                TEMPORARY_SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&directory).unwrap();
            Self(directory)
        }

        fn path(&self) -> PathBuf {
            ProjectConfig::path(&self.0)
        }

        fn write_config(&self, contents: &str) {
            fs::create_dir_all(self.path().parent().unwrap()).unwrap();
            fs::write(self.path(), contents).unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn missing_project_config_defaults_without_writing() {
        let fixture = Fixture::new();
        let config = ProjectConfig::load(&fixture.0).unwrap();
        assert!(config.autoplay);
        assert_eq!(config.playback_speed.multiplier(), 1.0);
        assert_eq!(config.playback_mode, PlaybackMode::Clip);
        assert!(config.copy_verify_hash);
        assert!(config.proxy.idle_render);
        assert_eq!(config.proxy.idle_seconds, 15);
        assert_eq!(config.proxy.hardware_decode, cfg!(target_os = "macos"));
        assert_eq!(config.version, 1);
        assert_eq!(config.file_view, FileView::Tree);
        assert_eq!(config.video.decode, VideoPreferences::default().decode);
        assert_eq!(config.video.encode, AccelerationMode::Hardware);
        assert_eq!(config.resolved_proxy_directory(&fixture.0), None);
        assert!(!fixture.path().exists());
        assert!(!fixture.0.join(".dit-folder").exists());
    }

    #[test]
    fn source_tape_mode_defaults_roundtrips_and_rejects_invalid_existing_config() {
        let fixture = Fixture::new();
        assert_eq!(
            ProjectConfig::load(&fixture.0).unwrap().playback_mode,
            PlaybackMode::Clip
        );
        let config = ProjectConfig {
            playback_mode: PlaybackMode::SourceTape,
            ..ProjectConfig::default()
        };
        config.save(&fixture.0).unwrap();
        assert_eq!(
            ProjectConfig::load(&fixture.0).unwrap().playback_mode,
            PlaybackMode::SourceTape
        );
        let invalid = r#"{"playback_mode":"unsupported"}"#;
        fs::write(fixture.path(), invalid).unwrap();
        assert!(ProjectConfig::load(&fixture.0).is_err());
        assert_eq!(fs::read_to_string(fixture.path()).unwrap(), invalid);
    }

    #[test]
    fn playback_speed_roundtrips_and_invalid_existing_values_are_preserved() {
        let fixture = Fixture::new();
        for rate in [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 4.0] {
            let config = ProjectConfig {
                playback_speed: PlaybackSpeed::try_from(rate).unwrap(),
                ..ProjectConfig::default()
            };
            config.save(&fixture.0).unwrap();
            assert_eq!(ProjectConfig::load(&fixture.0).unwrap(), config);
            let json: serde_json::Value =
                serde_json::from_slice(&fs::read(fixture.path()).unwrap()).unwrap();
            assert_eq!(json["playback_speed"], rate);
        }
        for invalid in [0.0, -1.0, 3.0, 4.1, f64::NAN, f64::INFINITY] {
            assert!(PlaybackSpeed::try_from(invalid).is_err());
        }
        for invalid in ["0", "-1", "3", "4.1", "null", "\"2\""] {
            let contents = format!("{{\"playback_speed\":{invalid}}}");
            fs::write(fixture.path(), &contents).unwrap();
            assert!(ProjectConfig::load(&fixture.0).is_err());
            assert_eq!(fs::read_to_string(fixture.path()).unwrap(), contents);
        }
    }

    #[test]
    fn config_roundtrips_relative_and_absolute_proxy_paths() {
        let fixture = Fixture::new();
        let mut config = ProjectConfig {
            autoplay: false,
            copy_verify_hash: false,
            file_view: FileView::List,
            proxy: ProxyPreferences {
                directory: Some(PathBuf::from(".folder-dit-proxies")),
                idle_render: false,
                idle_seconds: 45,
                hardware_decode: false,
            },
            ..ProjectConfig::default()
        };
        config.save(&fixture.0).unwrap();
        let loaded = ProjectConfig::load(&fixture.0).unwrap();
        assert_eq!(loaded, config);
        let serialized: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(fixture.path()).unwrap()).unwrap();
        assert_eq!(serialized["file_view"], "list");
        assert_eq!(serialized["copy_verify_hash"], false);
        assert_eq!(serialized["proxy"]["idle_render"], false);
        assert_eq!(serialized["proxy"]["idle_seconds"], 45);
        assert_eq!(serialized["proxy"]["hardware_decode"], false);
        assert_eq!(
            loaded.resolved_proxy_directory(&fixture.0),
            Some(fixture.0.join(".folder-dit-proxies"))
        );
        let absolute = fixture.0.join("External SSD").join("代理 缓存");
        assert!(absolute.is_absolute());
        config.file_view = FileView::Tree;
        config.proxy.idle_render = true;
        config.proxy.directory = Some(absolute.clone());
        config.save(&fixture.0).unwrap();
        let loaded = ProjectConfig::load(&fixture.0).unwrap();
        assert_eq!(loaded, config);
        assert_eq!(loaded.resolved_proxy_directory(&fixture.0), Some(absolute));
        assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 1);
    }

    #[test]
    fn omitted_settings_use_defaults() {
        let fixture = Fixture::new();
        for contents in ["{}", r#"{"proxy":{}}"#, r#"{"proxy":{"directory":null}}"#] {
            fixture.write_config(contents);
            assert_eq!(
                ProjectConfig::load(&fixture.0).unwrap(),
                ProjectConfig::default()
            );
        }
    }

    #[test]
    fn idle_delay_defaults_without_rewriting_older_configs_and_roundtrips() {
        let fixture = Fixture::new();
        for original in ["{}", r#"{"proxy":{"idle_render":false}}"#] {
            fixture.write_config(original);
            assert_eq!(
                ProjectConfig::load(&fixture.0).unwrap().proxy.idle_seconds,
                15
            );
            assert_eq!(fs::read_to_string(fixture.path()).unwrap(), original);
        }
        for seconds in [5, 15, 90, 3600] {
            let mut config = ProjectConfig::default();
            config.proxy.idle_seconds = seconds;
            config.save(&fixture.0).unwrap();
            assert_eq!(ProjectConfig::load(&fixture.0).unwrap(), config);
        }
    }

    #[test]
    fn invalid_idle_delays_preserve_authoritative_files_and_reject_saves() {
        let fixture = Fixture::new();
        for value in ["0", "4", "3601", "-1", "15.0", "15.5", "null", "\"15\""] {
            let original = format!(r#"{{"proxy":{{"idle_seconds":{value}}}}}"#);
            fixture.write_config(&original);
            assert!(ProjectConfig::load(&fixture.0).is_err(), "accepted {value}");
            assert!(ProjectConfig::default().save(&fixture.0).is_err());
            assert_eq!(fs::read_to_string(fixture.path()).unwrap(), original);
        }
        let original = r#"{"proxy":{"idle_seconds":20}}"#;
        fixture.write_config(original);
        for seconds in [0, 4, 3601, u64::MAX] {
            let mut config = ProjectConfig::default();
            config.proxy.idle_seconds = seconds;
            assert!(config.save(&fixture.0).is_err());
            assert_eq!(fs::read_to_string(fixture.path()).unwrap(), original);
        }
    }

    #[test]
    fn legacy_decode_choice_migrates_only_without_explicit_video_preferences() {
        let fixture = Fixture::new();
        for (enabled, expected) in [
            (false, AccelerationMode::Software),
            (true, AccelerationMode::Hardware),
        ] {
            fixture.write_config(&format!(r#"{{"proxy":{{"hardware_decode":{enabled}}}}}"#));
            let loaded = ProjectConfig::load(&fixture.0).unwrap();
            assert_eq!(loaded.video.decode, expected);
            assert_eq!(loaded.video.encode, AccelerationMode::Hardware);
            loaded.save(&fixture.0).unwrap();
            assert_eq!(ProjectConfig::load(&fixture.0).unwrap().video, loaded.video);
        }
        fixture.write_config(
            r#"{"proxy":{"hardware_decode":true},"video":{"decode":"software","encode":"software"}}"#,
        );
        let loaded = ProjectConfig::load(&fixture.0).unwrap();
        assert_eq!(loaded.video.decode, AccelerationMode::Software);
        assert_eq!(loaded.video.encode, AccelerationMode::Software);
    }

    #[test]
    fn malformed_or_unsupported_config_is_rejected() {
        let fixture = Fixture::new();
        for contents in [
            r#"{"video":{"decode":"auto"}}"#,
            r#"{"video":{"encode":"nvenc"}}"#,
            r#"{"video":{"extra":true}}"#,
            "",
            "{",
            "null",
            "[]",
            r#"{"version":2}"#,
            r#"{"version":0}"#,
            r#"{"autoplay":"false"}"#,
            r#"{"auto_play":false}"#,
            r#"{"file_view":"grid"}"#,
            r#"{"file_view":"Tree"}"#,
            r#"{"file_view":null}"#,
            r#"{"proxy":{"path":"cache"}}"#,
            r#"{"proxy":{"idle_render":"false"}}"#,
            r#"{"proxy":{"idle_render":null}}"#,
            r#"{"proxy":{"hardware_decode":"true"}}"#,
            r#"{"proxy":{"hardware_decode":null}}"#,
            r#"{"proxy":[]}"#,
            r#"{"proxy":{"directory":""}}"#,
            r#"{"proxy":{"directory":"   "}}"#,
            r#"{"proxy":{"directory":"cache\nother"}}"#,
            r#"{"proxy":{"directory":"cache\u0000"}}"#,
        ] {
            fixture.write_config(contents);
            assert!(
                ProjectConfig::load(&fixture.0).is_err(),
                "unexpectedly accepted {contents:?}"
            );
        }
    }

    #[test]
    fn invalid_save_preserves_existing_config() {
        let fixture = Fixture::new();
        let original = ProjectConfig::default();
        original.save(&fixture.0).unwrap();
        let mut invalid = original.clone();
        invalid.version = 2;
        assert!(invalid.save(&fixture.0).is_err());
        invalid.version = 1;
        invalid.proxy.directory = Some(PathBuf::new());
        assert!(invalid.save(&fixture.0).is_err());
        assert_eq!(ProjectConfig::load(&fixture.0).unwrap(), original);
        assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 1);
    }

    #[test]
    fn proxy_directory_cannot_be_project_root_or_ancestor() {
        let fixture = Fixture::new();
        for directory in [
            PathBuf::from("."),
            PathBuf::from(".."),
            PathBuf::from("cache/.."),
            fixture.0.clone(),
            fixture.0.parent().unwrap().to_path_buf(),
        ] {
            let mut config = ProjectConfig::default();
            config.proxy.directory = Some(directory);
            assert!(config.save(&fixture.0).is_err());
            fixture.write_config(&serde_json::to_string(&config).unwrap());
            assert!(ProjectConfig::load(&fixture.0).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn symlink_to_project_root_is_not_a_proxy_directory() {
        let fixture = Fixture::new();
        let alias = fixture.0.join("project-link");
        std::os::unix::fs::symlink(&fixture.0, &alias).unwrap();
        let mut config = ProjectConfig::default();
        config.proxy.directory = Some(alias);
        assert!(config.save(&fixture.0).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_proxy_path_is_rejected_without_writing() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        let fixture = Fixture::new();
        let mut config = ProjectConfig::default();
        config.proxy.directory = Some(PathBuf::from(OsString::from_vec(vec![b'/', 0xff])));
        assert!(config.save(&fixture.0).is_err());
        assert!(!fixture.path().exists());
    }

    #[test]
    fn legacy_config_read_is_side_effect_free_and_paths_stay_project_relative() {
        let fixture = Fixture::new();
        let legacy = fixture.0.join(LEGACY_CONFIG_FILENAME);
        let contents =
            r#"{"autoplay":false,"file_view":"list","proxy":{"directory":".folder-dit-proxies"}}"#;
        fs::write(&legacy, contents).unwrap();
        let loaded = ProjectConfig::load(&fixture.0).unwrap();
        assert!(!loaded.autoplay);
        assert_eq!(loaded.file_view, FileView::List);
        assert_eq!(
            loaded.resolved_proxy_directory(&fixture.0),
            Some(fixture.0.join(".folder-dit-proxies"))
        );
        assert_eq!(fs::read_to_string(legacy).unwrap(), contents);
        assert!(!fixture.0.join(".dit-folder").exists());
    }

    #[test]
    fn migration_backs_up_validated_config_before_removing_legacy_file() {
        let fixture = Fixture::new();
        let legacy = fixture.0.join(LEGACY_CONFIG_FILENAME);
        let contents = r#"{"autoplay":false,"proxy":{"directory":".folder-dit-proxies"}}"#;
        fs::write(&legacy, contents).unwrap();
        let migrated = ProjectConfig::migrate_legacy(&fixture.0).unwrap();
        assert!(!legacy.exists());
        assert_eq!(ProjectConfig::load(&fixture.0).unwrap(), migrated);
        assert_eq!(
            migrated.resolved_proxy_directory(&fixture.0),
            Some(fixture.0.join(".folder-dit-proxies"))
        );
        let backups = fs::read_dir(fixture.0.join(".dit-folder/backups"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read_to_string(&backups[0]).unwrap(), contents);
        assert_eq!(ProjectConfig::migrate_legacy(&fixture.0).unwrap(), migrated);
        assert_eq!(
            fs::read_dir(fixture.0.join(".dit-folder/backups"))
                .unwrap()
                .count(),
            1
        );
    }

    #[test]
    fn existing_local_config_wins_without_deleting_or_overwriting_legacy() {
        let fixture = Fixture::new();
        let local = ProjectConfig {
            autoplay: false,
            ..ProjectConfig::default()
        };
        local.save(&fixture.0).unwrap();
        let legacy = fixture.0.join(LEGACY_CONFIG_FILENAME);
        fs::write(&legacy, "{malformed legacy").unwrap();
        assert_eq!(ProjectConfig::migrate_legacy(&fixture.0).unwrap(), local);
        assert_eq!(ProjectConfig::load(&fixture.0).unwrap(), local);
        assert_eq!(fs::read_to_string(legacy).unwrap(), "{malformed legacy");
        assert!(!fixture.0.join(".dit-folder/backups").exists());
    }

    #[test]
    fn invalid_legacy_config_is_preserved_and_not_published() {
        let fixture = Fixture::new();
        let legacy = fixture.0.join(LEGACY_CONFIG_FILENAME);
        fs::write(&legacy, r#"{"version":999}"#).unwrap();
        assert!(ProjectConfig::migrate_legacy(&fixture.0).is_err());
        assert!(!fixture.path().exists());
        assert_eq!(fs::read_to_string(legacy).unwrap(), r#"{"version":999}"#);
        assert!(!fixture.0.join(".dit-folder").exists());
    }

    #[test]
    fn absolute_custom_proxy_path_survives_migration() {
        let fixture = Fixture::new();
        let custom = fixture.0.join("External SSD/custom proxies");
        let config = ProjectConfig {
            proxy: ProxyPreferences {
                directory: Some(custom.clone()),
                ..ProxyPreferences::default()
            },
            ..ProjectConfig::default()
        };
        fs::write(
            fixture.0.join(LEGACY_CONFIG_FILENAME),
            config.serialized().unwrap(),
        )
        .unwrap();
        let migrated = ProjectConfig::migrate_legacy(&fixture.0).unwrap();
        assert_eq!(migrated.proxy.directory, Some(custom.clone()));
        assert_eq!(migrated.resolved_proxy_directory(&fixture.0), Some(custom));
    }
}
