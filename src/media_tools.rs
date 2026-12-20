//! Machine-local FFmpeg discovery. Environment overrides take precedence over
//! the saved installation directory, inherited PATH and finally known package
//! manager locations. No shell is used.
mod discovery;
mod installer;
pub use discovery::package_manager;
pub use installer::{install_command, run_installer};

use crate::proxy_process::{self, Files, Limits, Permit};
use serde::{Deserialize, Serialize};
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::Duration;

static SEQUENCE: AtomicU64 = AtomicU64::new(0);
const TOOLS: [&str; 3] = ["ffmpeg", "ffprobe", "ffplay"];

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Config {
    version: u32,
    directory: PathBuf,
}

pub fn default_path() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("FOLDER_MEDIA_TOOLS_CONFIG") {
        let path = PathBuf::from(path);
        if !path.is_absolute() || path.file_name().is_none() {
            return Err("FOLDER_MEDIA_TOOLS_CONFIG 必须是配置文件的绝对路径".into());
        }
        return Ok(path);
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .ok_or("无法确定用户主目录")?;
    Ok(PathBuf::from(home).join(".folder/media-tools.json"))
}

fn load(path: &Path) -> Result<Option<PathBuf>, String> {
    let contents = match fs::read(path) {
        Ok(value) => value,
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound && path.symlink_metadata().is_err() =>
        {
            return Ok(None);
        }
        Err(error) => return Err(format!("无法读取 FFmpeg 配置：{error}")),
    };
    let config: Config = serde_json::from_slice(&contents)
        .map_err(|error| format!("FFmpeg 配置无效，原文件已保留：{error}"))?;
    if config.version != 1 || !config.directory.is_absolute() {
        return Err("FFmpeg 配置版本或目录无效，原文件已保留".into());
    }
    Ok(Some(config.directory))
}

/// Settings errors cannot be repaired by installing another copy of FFmpeg.
/// Check before offering an installer and again when the owner starts one.
pub fn validated_config_path() -> Result<PathBuf, String> {
    let path = default_path()?;
    load(&path)?;
    Ok(path)
}

fn tool_path(directory: &Path, tool: &str) -> PathBuf {
    directory.join(if cfg!(windows) {
        format!("{tool}.exe")
    } else {
        tool.to_string()
    })
}

fn resolve(tool: &str, directory: Option<&Path>, override_value: Option<OsString>) -> OsString {
    override_value.unwrap_or_else(|| {
        directory.map_or_else(
            || discovery::path_or_package(tool),
            |path| tool_path(path, tool).into_os_string(),
        )
    })
}

/// Call on media workers, never while rendering. An invalid config remains on
/// disk and is surfaced by `check`; PATH still permits unrelated CLI work.
pub fn executable(tool: &str) -> OsString {
    let directory = default_path().and_then(|path| load(&path)).ok().flatten();
    resolve(
        tool,
        directory.as_deref(),
        std::env::var_os(format!("FOLDER_{}", tool.to_ascii_uppercase())),
    )
}

/// Construct a media-tool process without opening a Windows console. Keep its
/// standard streams available for the caller's capture and cancellation logic.
pub fn command(executable: impl AsRef<OsStr>) -> Command {
    let command = Command::new(executable);
    #[cfg(windows)]
    let command = {
        use std::os::windows::process::CommandExt;
        let mut command = command;
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        command
    };
    command
}

fn verify(tool: &str, executable: OsString, cancel: &AtomicBool) -> Result<(), String> {
    let permit = Permit::acquire(cancel, false)?.ok_or("视频工具检查资源不可用")?;
    let files = Files::new(&std::env::temp_dir().join("folder-tool-check"))?;
    let mut command = command(&executable);
    command.args(["-version"]);
    let completed = proxy_process::run(
        command,
        files,
        permit,
        cancel,
        &Mutex::new(None),
        Limits {
            wall: Duration::from_secs(3),
            stalled: None,
            stdout_bytes: 256 * 1024,
        },
        || {},
    )
    .map_err(|error| {
        format!(
            "{tool} 无法运行（{}）：{error}",
            Path::new(&executable).display()
        )
    })?;
    if !completed.status.success()
        || !String::from_utf8_lossy(&completed.stdout).starts_with(&format!("{tool} version"))
    {
        return Err(format!("{tool} 版本检查失败，请选择完整的 FFmpeg 安装目录"));
    }
    Ok(())
}

pub fn check(config_path: &Path, cancel: &AtomicBool) -> Result<(), String> {
    let directory = load(config_path)?;
    let mut errors = Vec::new();
    for tool in TOOLS {
        let executable = resolve(
            tool,
            directory.as_deref(),
            std::env::var_os(format!("FOLDER_{}", tool.to_ascii_uppercase())),
        );
        if let Err(error) = verify(tool, executable, cancel) {
            errors.push(error);
        }
        if cancel.load(Ordering::Relaxed) {
            return Err("视频工具检查已取消".into());
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

pub fn configure(config_path: &Path, selected: &Path, cancel: &AtomicBool) -> Result<(), String> {
    load(config_path)?;
    if !selected.is_absolute()
        || selected.file_name() != tool_path(Path::new(""), "ffmpeg").file_name()
    {
        return Err("请选择 ffmpeg 可执行文件（Windows 为 ffmpeg.exe）".into());
    }
    // Keep the selected directory (including symlinks such as Homebrew's bin)
    // so its ffprobe/ffplay siblings resolve in the same installation.
    let directory = selected
        .parent()
        .ok_or("FFmpeg 路径缺少目录")?
        .to_path_buf();
    for tool in TOOLS {
        verify(tool, tool_path(&directory, tool).into_os_string(), cancel)?;
    }
    save(config_path, directory, cancel)?;
    check(config_path, cancel)
}

fn save(path: &Path, directory: PathBuf, cancel: &AtomicBool) -> Result<(), String> {
    load(path)?;
    let parent = path.parent().ok_or("FFmpeg 配置缺少目录")?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let temporary = path.with_extension(format!(
        "{}.{}.tmp",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|error| error.to_string())?;
        serde_json::to_writer_pretty(
            &mut file,
            &Config {
                version: 1,
                directory,
            },
        )
        .map_err(|error| error.to_string())?;
        file.write_all(b"\n")
            .and_then(|()| file.sync_all())
            .map_err(|error| error.to_string())?;
        drop(file);
        if cancel.load(Ordering::Relaxed) {
            return Err("视频工具设置已取消".into());
        }
        load(path)?;
        if path.symlink_metadata().is_ok() {
            fs::rename(&temporary, path).map_err(|error| error.to_string())?;
        } else {
            crate::file_ops::publish_file_without_overwrite(&temporary, path)
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    })();
    let _ = fs::remove_file(temporary);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn background_process_has_no_console_and_preserves_output() {
        let output = command(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "media_tools::tests::console_process_fixture",
                "--ignored",
                "--nocapture",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("stdout preserved"));
        assert!(String::from_utf8_lossy(&output.stderr).contains("stderr preserved"));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "subprocess fixture for background_process_has_no_console_and_preserves_output"]
    fn console_process_fixture() {
        // SAFETY: Read-only query for this fixture process's console window.
        assert!(unsafe { windows_sys::Win32::System::Console::GetConsoleWindow() }.is_null());
        println!("stdout preserved");
        eprintln!("stderr preserved");
    }

    #[test]
    fn explicit_overrides_win_over_saved_directory_and_path() {
        let root = std::env::temp_dir().join("folder tools 空格");
        assert_eq!(
            resolve("ffmpeg", Some(&root), Some("custom-ffmpeg".into())),
            OsString::from("custom-ffmpeg")
        );
        assert_eq!(
            resolve("ffprobe", Some(&root), None),
            tool_path(&root, "ffprobe").into_os_string()
        );
        assert_eq!(
            resolve("ffplay", None, Some("custom-ffplay".into())),
            OsString::from("custom-ffplay")
        );
    }

    #[test]
    fn persistence_replaces_existing_valid_configuration() {
        let root = std::env::temp_dir().join(format!(
            "folder-tools-replace-test-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let path = root.join("media-tools.json");
        let first_directory = root.join("first installation");
        let second_directory = root.join("second installation");
        let cancel = AtomicBool::new(false);

        save(&path, first_directory.clone(), &cancel).unwrap();
        assert_eq!(load(&path).unwrap(), Some(first_directory));
        save(&path, second_directory.clone(), &cancel).unwrap();
        assert_eq!(load(&path).unwrap(), Some(second_directory));
        let remaining_files: Vec<_> = fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(remaining_files, vec![path]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn persistence_preserves_invalid_config_and_cancelled_changes() {
        let root = std::env::temp_dir().join(format!(
            "folder-tools-test-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let path = root.join("media-tools.json");
        let cancel = AtomicBool::new(false);
        assert_eq!(load(&path).unwrap(), None);
        save(&path, root.clone(), &cancel).unwrap();
        assert_eq!(load(&path).unwrap(), Some(root.clone()));
        let original = fs::read(&path).unwrap();
        cancel.store(true, Ordering::Relaxed);
        assert!(save(&path, root.join("changed"), &cancel).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        fs::write(&path, b"invalid").unwrap();
        assert!(save(&path, root.clone(), &AtomicBool::new(false)).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"invalid");
        fs::remove_dir_all(root).unwrap();
    }
}
