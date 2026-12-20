//! Lookup only. Never launch a package manager or modify PATH or settings.
use super::{TOOLS, tool_path};
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};

const BREW_BINS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];
const PORT_BIN: &str = "/opt/local/bin";

fn executable_file(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    metadata.is_file()
}

fn on_path(path: &OsStr, name: &Path) -> Option<PathBuf> {
    env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|file| executable_file(file))
}

fn absolute_variable(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

// Prefer Homebrew even when only MacPorts is present on Finder's PATH.
fn mac_manager(
    path: &OsStr,
    brew_bins: &[&Path],
    port_bin: &Path,
) -> Option<(&'static str, PathBuf)> {
    for (name, bins) in [
        ("brew", brew_bins),
        ("port", std::slice::from_ref(&port_bin)),
    ] {
        let file = on_path(path, Path::new(name)).or_else(|| {
            bins.iter()
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(name))
                .find(|file| executable_file(file))
        });
        if let Some(file) = file {
            return Some((name, file));
        }
    }
    None
}

/// Called on the tool-check worker. Finder can omit package managers from
/// PATH. WinGet normally has an app execution alias under WindowsApps.
pub fn package_manager() -> Option<&'static str> {
    manager_executable().map(|(name, _)| name)
}

// Resolve locally again at launch. Never accept an executable path from IPC,
// use a relative PATH entry, or rely on the OS's bare-name executable search.
pub(super) fn manager_executable() -> Option<(&'static str, PathBuf)> {
    let path = env::var_os("PATH").unwrap_or_default();
    match env::consts::OS {
        "macos" => mac_manager(&path, &BREW_BINS.map(Path::new), Path::new(PORT_BIN)),
        "windows" => on_path(&path, Path::new("winget.exe"))
            .or_else(|| {
                absolute_variable("LOCALAPPDATA")
                    .map(|dir| dir.join("Microsoft/WindowsApps/winget.exe"))
                    .filter(|file| executable_file(file))
            })
            .map(|file| ("winget", file)),
        _ => None,
    }
}

fn complete(dir: &Path) -> bool {
    TOOLS
        .iter()
        .all(|tool| executable_file(&tool_path(dir, tool)))
}

fn winget_bin(root: PathBuf) -> Option<PathBuf> {
    let links = root.join("Links");
    if complete(&links) {
        return Some(links);
    }
    // Some WinGet configurations add the versioned bin directory to future
    // processes' PATH instead of creating Links. Inspect only the two packages
    // we recommend, one version level deep, even if a package is malformed.
    let packages = if cfg!(target_arch = "aarch64") {
        ["BtbN.FFmpeg.GPL", "Gyan.FFmpeg"]
    } else {
        ["Gyan.FFmpeg", "BtbN.FFmpeg.GPL"]
    };
    for id in packages {
        let dir = root.join(format!(
            "Packages/{id}_Microsoft.Winget.Source_8wekyb3d8bbwe"
        ));
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.take(32).flatten() {
            if entry.file_name().to_string_lossy().starts_with("ffmpeg-")
                && entry.file_type().is_ok_and(|ty| ty.is_dir())
            {
                let bin = entry.path().join("bin");
                if complete(&bin) {
                    return Some(bin);
                }
            }
        }
    }
    None
}

fn package_bin() -> Option<PathBuf> {
    match env::consts::OS {
        "macos" => BREW_BINS
            .into_iter()
            .chain([PORT_BIN])
            .map(PathBuf::from)
            .find(|dir| complete(dir)),
        "windows" => absolute_variable("LOCALAPPDATA")
            .map(|dir| dir.join("Microsoft/WinGet"))
            .into_iter()
            .chain(absolute_variable("ProgramFiles").map(|dir| dir.join("WinGet")))
            .find_map(winget_bin),
        _ => None,
    }
}

pub(super) fn path_or_package(tool: &str) -> OsString {
    if !cfg!(any(target_os = "macos", windows)) || !TOOLS.contains(&tool) {
        return tool.into();
    }
    lookup(tool, &env::var_os("PATH").unwrap_or_default(), package_bin)
}

fn lookup(tool: &str, path: &OsStr, fallback: impl FnOnce() -> Option<PathBuf>) -> OsString {
    if on_path(path, &tool_path(Path::new(""), tool)).is_none()
        && let Some(dir) = fallback()
    {
        return tool_path(&dir, tool).into_os_string();
    }
    tool.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stub(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, []).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn recheck_discovers_new_tools_but_keeps_path_precedence() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("bin");
        let path = env::join_paths([tmp.path()]).unwrap();
        let resolve = || lookup("ffplay", &path, || complete(&bin).then(|| bin.clone()));
        assert_eq!(resolve(), "ffplay");
        for tool in TOOLS {
            stub(&tool_path(&bin, tool));
        }
        assert_eq!(resolve(), tool_path(&bin, "ffplay"));
        stub(&tool_path(tmp.path(), "ffplay"));
        assert_eq!(resolve(), "ffplay");
    }

    #[test]
    fn macports_is_detected_with_or_without_path_after_homebrew() {
        let tmp = tempfile::tempdir().unwrap();
        let brew = tmp.path().join("homebrew/bin");
        let port = tmp.path().join("local/bin");
        let empty = OsStr::new("");
        let path = env::join_paths([&port]).unwrap();
        assert_eq!(mac_manager(&path, &[&brew], &port), None);
        stub(&port.join("port"));
        assert_eq!(
            mac_manager(empty, &[&brew], &port),
            Some(("port", port.join("port")))
        );
        assert_eq!(
            mac_manager(&path, &[], tmp.path()),
            Some(("port", port.join("port")))
        );
        stub(&brew.join("brew"));
        assert_eq!(
            mac_manager(&path, &[&brew], &port),
            Some(("brew", brew.join("brew")))
        );
    }

    #[test]
    fn manager_path_requires_an_executable_file() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("tools here");
        let path = env::join_paths([Path::new("."), &bin]).unwrap();
        for name in ["brew", "winget.exe"].map(Path::new) {
            let file = bin.join(name);
            fs::create_dir_all(&file).unwrap();
            assert!(on_path(&path, name).is_none());
            fs::remove_dir(&file).unwrap();
            stub(&file);
            assert_eq!(on_path(&path, name).as_deref(), Some(file.as_path()));
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
                assert!(on_path(&path, name).is_none());
            }
        }
    }

    #[test]
    fn winget_finds_complete_installs_after_path_was_inherited() {
        for id in ["Gyan.FFmpeg", "BtbN.FFmpeg.GPL"] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path();
            let bin = root.join(format!(
                "Packages/{id}_Microsoft.Winget.Source_8wekyb3d8bbwe/ffmpeg-test/bin"
            ));
            stub(&tool_path(&bin, "ffmpeg"));
            stub(&tool_path(&bin, "ffprobe"));
            assert_eq!(winget_bin(root.into()), None);
            stub(&tool_path(&bin, "ffplay"));
            assert_eq!(winget_bin(root.into()), Some(bin));
            let links = root.join("Links");
            for tool in TOOLS {
                stub(&tool_path(&links, tool));
            }
            assert_eq!(winget_bin(root.into()), Some(links));
        }
    }
}
