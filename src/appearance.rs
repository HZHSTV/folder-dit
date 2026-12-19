//! Host-wide display and preview audio preferences, independent of media projects.
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMPORARY_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AppearanceMode {
    #[default]
    Auto,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum Language {
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "zh-CN")]
    SimplifiedChinese,
    #[serde(rename = "en")]
    English,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "u8")]
pub struct VolumePercent(u8);

impl TryFrom<u8> for VolumePercent {
    type Error = String;

    fn try_from(percent: u8) -> Result<Self, Self::Error> {
        if percent <= 100 {
            Ok(Self(percent))
        } else {
            Err("预览音量必须是 0 到 100 的整数".into())
        }
    }
}

impl VolumePercent {
    pub fn get(self) -> u8 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewAudio {
    pub muted: bool,
    pub volume: VolumePercent,
}

impl Default for PreviewAudio {
    fn default() -> Self {
        Self {
            muted: true,
            volume: VolumePercent(50),
        }
    }
}

impl PreviewAudio {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn effective_volume(self) -> u8 {
        if self.muted { 0 } else { self.volume.get() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AppearanceConfig {
    version: u32,
    pub mode: AppearanceMode,
    #[serde(default)]
    pub language: Language,
    #[serde(default)]
    pub fullscreen: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub onboarding_complete: bool,
    #[serde(default, skip_serializing_if = "PreviewAudio::is_default")]
    pub preview_audio: PreviewAudio,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            version: 1,
            mode: AppearanceMode::default(),
            language: Language::default(),
            fullscreen: false,
            onboarding_complete: false,
            preview_audio: PreviewAudio::default(),
        }
    }
}

pub fn default_path() -> Result<PathBuf, String> {
    if let Some(value) = std::env::var_os("FOLDER_APPEARANCE_CONFIG") {
        return override_path(&value);
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .ok_or_else(|| "无法确定用户主目录".to_string())?;
    Ok(PathBuf::from(home).join(".folder/appearance.json"))
}

fn override_path(value: &OsStr) -> Result<PathBuf, String> {
    let path = PathBuf::from(value);
    if !path.is_absolute() || path.file_name().is_none() {
        return Err("FOLDER_APPEARANCE_CONFIG 必须是外观配置文件的绝对路径".into());
    }
    Ok(path)
}

/// Missing settings use Auto without creating a file or directory.
pub fn load(path: &Path) -> Result<AppearanceMode, String> {
    load_config(path).map(|config| config.mode)
}

/// Read the host preferences, supplying defaults for older version-1 files.
pub fn load_config(path: &Path) -> Result<AppearanceConfig, String> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // A dangling link is an existing authoritative entry, not missing
            // settings that a save may silently replace.
            if path.symlink_metadata().is_ok() {
                return Err("外观配置文件无法读取，原文件已保留".into());
            }
            return Ok(AppearanceConfig::default());
        }
        Err(error) => return Err(format!("无法读取外观配置：{error}")),
    };
    let config: AppearanceConfig =
        serde_json::from_str(&contents).map_err(|error| format!("外观配置格式无效：{error}"))?;
    if config.version != 1 {
        return Err(format!(
            "不支持外观配置版本 {}，原文件已保留",
            config.version
        ));
    }
    Ok(config)
}

/// Publish a complete replacement only after validating the existing file.
/// Errors leave the requested mode unapplied and preserve existing settings.
pub fn save(path: &Path, mode: AppearanceMode) -> Result<(), String> {
    let mut config = load_config(path)?;
    config.mode = mode;
    save_config(path, &config)
}

/// Change language without discarding the saved appearance mode.
pub fn save_language(path: &Path, language: Language) -> Result<(), String> {
    let mut config = load_config(path)?;
    config.language = language;
    save_config(path, &config)
}

pub fn save_fullscreen(path: &Path, enabled: bool) -> Result<(), String> {
    let mut config = load_config(path)?;
    config.fullscreen = enabled;
    save_config(path, &config)
}

pub fn save_preview_audio(path: &Path, audio: PreviewAudio) -> Result<(), String> {
    let mut config = load_config(path)?;
    config.preview_audio = audio;
    save_config(path, &config)
}

pub fn finish_onboarding(path: &Path) -> Result<(), String> {
    let mut config = load_config(path)?;
    if config.onboarding_complete {
        return Ok(());
    }
    config.onboarding_complete = true;
    save_config(path, &config)
}

fn save_config(path: &Path, config: &AppearanceConfig) -> Result<(), String> {
    let filename = path.file_name().ok_or("外观配置路径缺少文件名")?;
    let parent = path.parent().ok_or("外观配置路径缺少目录")?;
    fs::create_dir_all(parent).map_err(|error| format!("无法创建外观配置目录：{error}"))?;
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
        .map_err(|error| format!("无法创建临时外观配置：{error}"))?;
    let result = (|| {
        serde_json::to_writer_pretty(&mut file, config)
            .map_err(|error| format!("无法写入外观配置：{error}"))?;
        file.write_all(b"\n")
            .and_then(|()| file.sync_all())
            .map_err(|error| format!("无法同步外观配置：{error}"))?;
        drop(file);
        // A different launch or external editor may have changed the file while
        // the replacement was written. Revalidate immediately before publishing.
        load(path)?;
        if path.symlink_metadata().is_ok() {
            fs::rename(&temporary, path).map_err(|error| format!("无法替换外观配置：{error}"))?;
        } else {
            crate::file_ops::publish_file_without_overwrite(&temporary, path)
                .map_err(|error| format!("无法保存外观配置：{error}"))?;
        }
        Ok(())
    })();
    let _ = fs::remove_file(&temporary);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    static FIXTURE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            Self(std::env::temp_dir().join(format!(
                "folder-appearance-{}-{unique}-{}",
                std::process::id(),
                FIXTURE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
            )))
        }
        fn path(&self) -> PathBuf {
            self.0.join("settings/appearance.json")
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn missing_appearance_defaults_to_auto_without_writes() {
        let fixture = Fixture::new();
        assert_eq!(load(&fixture.path()).unwrap(), AppearanceMode::Auto);
        assert_eq!(
            load_config(&fixture.path()).unwrap().language,
            Language::Auto
        );
        assert!(!fixture.0.exists());
    }

    #[test]
    fn all_modes_roundtrip_in_one_versioned_global_file() {
        let fixture = Fixture::new();
        for (mode, wire) in [
            (AppearanceMode::Dark, "dark"),
            (AppearanceMode::Light, "light"),
            (AppearanceMode::Auto, "auto"),
        ] {
            save(&fixture.path(), mode).unwrap();
            assert_eq!(load(&fixture.path()).unwrap(), mode);
            let json: serde_json::Value =
                serde_json::from_slice(&fs::read(fixture.path()).unwrap()).unwrap();
            assert_eq!(
                json,
                serde_json::json!({"version":1,"mode":wire,"language":"auto","fullscreen":false})
            );
            assert_eq!(
                fs::read_dir(fixture.path().parent().unwrap())
                    .unwrap()
                    .count(),
                1
            );
        }
    }

    #[test]
    fn invalid_or_future_config_cannot_be_overwritten() {
        let fixture = Fixture::new();
        fs::create_dir_all(fixture.path().parent().unwrap()).unwrap();
        for original in [
            "not json",
            r#"{"version":2,"mode":"dark"}"#,
            r#"{"version":0,"mode":"dark"}"#,
            r#"{"version":1,"mode":"unknown"}"#,
            r#"{"mode":"dark"}"#,
            r#"{"version":1,"mode":"auto","extra":true}"#,
            r#"{"version":1,"mode":"auto","language":"fr"}"#,
            r#"{"version":1,"mode":"auto","language":null}"#,
        ] {
            fs::write(fixture.path(), original).unwrap();
            assert!(load(&fixture.path()).is_err());
            assert!(save(&fixture.path(), AppearanceMode::Light).is_err());
            assert!(save_language(&fixture.path(), Language::English).is_err());
            assert_eq!(fs::read_to_string(fixture.path()).unwrap(), original);
            assert_eq!(
                fs::read_dir(fixture.path().parent().unwrap())
                    .unwrap()
                    .count(),
                1
            );
        }
    }

    #[test]
    fn language_is_backward_compatible_and_mode_changes_preserve_it() {
        let fixture = Fixture::new();
        fs::create_dir_all(fixture.path().parent().unwrap()).unwrap();
        let legacy = r#"{"version":1,"mode":"dark"}"#;
        fs::write(fixture.path(), legacy).unwrap();
        let loaded = load_config(&fixture.path()).unwrap();
        assert_eq!(loaded.mode, AppearanceMode::Dark);
        assert_eq!(loaded.language, Language::Auto);
        assert_eq!(fs::read_to_string(fixture.path()).unwrap(), legacy);
        for (language, wire) in [
            (Language::English, "en"),
            (Language::SimplifiedChinese, "zh-CN"),
            (Language::Auto, "auto"),
        ] {
            save_language(&fixture.path(), language).unwrap();
            assert_eq!(
                load_config(&fixture.path()).unwrap().mode,
                AppearanceMode::Dark
            );
            save(&fixture.path(), AppearanceMode::Light).unwrap();
            let loaded = load_config(&fixture.path()).unwrap();
            assert_eq!(loaded.mode, AppearanceMode::Light);
            assert_eq!(loaded.language, language);
            let json: serde_json::Value =
                serde_json::from_slice(&fs::read(fixture.path()).unwrap()).unwrap();
            assert_eq!(json["version"], 1);
            assert_eq!(json["language"], wire);
            save(&fixture.path(), AppearanceMode::Dark).unwrap();
        }
    }

    #[test]
    fn override_requires_absolute_file_path() {
        let fixture = Fixture::new();
        assert_eq!(
            override_path(fixture.path().as_os_str()).unwrap(),
            fixture.path()
        );
        for path in [
            Path::new(""),
            Path::new("relative.json"),
            std::env::temp_dir().ancestors().last().unwrap(),
        ] {
            assert!(override_path(path.as_os_str()).is_err());
        }
    }

    #[test]
    fn fullscreen_defaults_off_and_all_preferences_preserve_each_other() {
        let fixture = Fixture::new();
        assert!(!load_config(&fixture.path()).unwrap().fullscreen);
        save_fullscreen(&fixture.path(), true).unwrap();
        save(&fixture.path(), AppearanceMode::Dark).unwrap();
        save_language(&fixture.path(), Language::English).unwrap();
        assert!(load_config(&fixture.path()).unwrap().fullscreen);
        save_fullscreen(&fixture.path(), false).unwrap();
        let config = load_config(&fixture.path()).unwrap();
        assert_eq!(config.mode, AppearanceMode::Dark);
        assert_eq!(config.language, Language::English);
        fs::write(
            fixture.path(),
            r#"{"version":1,"mode":"auto","fullscreen":"yes"}"#,
        )
        .unwrap();
        let original = fs::read(fixture.path()).unwrap();
        assert!(save_fullscreen(&fixture.path(), true).is_err());
        assert_eq!(fs::read(fixture.path()).unwrap(), original);
    }
}
