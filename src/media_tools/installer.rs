//! Explicit owner requests only. Installation and one optional source update
//! use fixed argument lists. Nothing from the UI is interpreted as a command.
use super::{command, discovery};
use crate::proxy_process;
use std::env;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_LOG: usize = 4096;

/// Copyable terminal commands. MacPorts requires elevation and is strictly
/// manual. Only the fixed brew and WinGet arguments can be run by the app.
pub fn install_command(manager: Option<&str>, arm64: bool) -> Option<&'static str> {
    match manager {
        Some("brew") => Some("brew install ffmpeg"),
        Some("port") => Some("sudo port install ffmpeg"),
        Some("winget") if arm64 => Some(
            "winget install --id BtbN.FFmpeg.GPL --exact --source winget --architecture arm64 --disable-interactivity",
        ),
        Some("winget") => {
            Some("winget install --id Gyan.FFmpeg --exact --source winget --disable-interactivity")
        }
        _ => None,
    }
}

/// Called on the controller worker. The caller verifies all three media tools
/// again after success. This function never writes the app's tool preferences.
pub fn run_installer(manager: &str, retry: bool, cancel: &AtomicBool) -> Result<String, String> {
    if !matches!(manager, "brew" | "winget") {
        return Err("FFmpeg setup: unsupported package manager".into());
    }
    let (name, executable) = discovery::manager_executable()
        .filter(|(name, path)| *name == manager && path.is_absolute())
        .ok_or("FFmpeg setup: package manager unavailable")?;
    let working_dir = tempfile::tempdir().map_err(|err| format!("FFmpeg setup: {err}"))?;
    run_steps(name, retry, cancel, |line| {
        let mut process = command(&executable);
        process
            .current_dir(working_dir.path())
            .args(line.split_ascii_whitespace().skip(1))
            .env_clear();
        // Do not forward application, development or signing credentials to
        // the installer. Keep the host's user profile and OS runtime paths.
        for key in [
            "HOME",
            "USER",
            "LOGNAME",
            "LANG",
            "LC_ALL",
            "TMPDIR",
            "TEMP",
            "TMP",
            "SystemRoot",
            "WINDIR",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "ProgramData",
            "USERPROFILE",
            "USERNAME",
            "LOCALAPPDATA",
            "APPDATA",
            "PATHEXT",
            "ComSpec",
        ] {
            if let Some(value) = env::var_os(key) {
                process.env(key, value);
            }
        }
        if let Some(path) = env::var_os("PATH")
            && let Ok(path) = env::join_paths(env::split_paths(&path).filter(|p| p.is_absolute()))
        {
            process.env("PATH", path);
        }
        if name == "brew" {
            process
                .env("HOMEBREW_NO_ANALYTICS", "1")
                .env("HOMEBREW_NO_ENV_HINTS", "1")
                .env("GIT_TERMINAL_PROMPT", "0");
        }
        process
    })
}

fn run_steps(
    manager: &str,
    retry: bool,
    cancel: &AtomicBool,
    mut process: impl FnMut(&'static str) -> Command,
) -> Result<String, String> {
    let install = install_command(Some(manager), cfg!(target_arch = "aarch64"))
        .filter(|line| line.split_ascii_whitespace().next() == Some(manager))
        .ok_or("FFmpeg setup: unsupported package manager")?;
    let update = match (manager, retry) {
        ("brew", true) => Some("brew update"),
        ("winget", true) => Some("winget source update --name winget --disable-interactivity"),
        _ => None,
    };
    let mut log = String::new();
    for line in update.into_iter().chain([install]) {
        if cancel.load(Ordering::Acquire) {
            return Err("FFmpeg setup cancelled".into());
        }
        let result = proxy_process::run_installer(process(line), cancel);
        if cancel.load(Ordering::Acquire) {
            return Err("FFmpeg setup cancelled".into());
        }
        // Keep both command names and exit statuses on retry, even when the
        // manager emits a large changelog during its successful update.
        let output = match result {
            Ok(output) => output,
            Err(error) => {
                let detail = match error.as_str() {
                    "代理编码超时" => "Command timed out after 10 minutes",
                    "代理编码输出超过限制" => "Command output exceeded 1 MiB",
                    _ => error.strip_prefix("无法启动代理编码：").unwrap_or(&error),
                };
                log.push_str(&format!("$ {line}\n{detail}"));
                log.truncate(log.floor_char_boundary(MAX_LOG));
                return Err(log);
            }
        };
        log.push_str(&format!("$ {line}\n{}\n", output.status));
        let budget = if Some(line) == update && output.status.success() {
            MAX_LOG / 4
        } else {
            MAX_LOG
        };
        append_diagnostics(&mut log, &output.stdout, &output.stderr, budget);
        if !output.status.success() {
            return Err(log);
        }
    }
    Ok(log)
}

// Prefer recent stderr diagnostics to download progress. The owner reviews
// the log locally before sharing. Drop common credential and signed URL lines.
fn append_diagnostics(log: &mut String, stdout: &[u8], stderr: &[u8], budget: usize) {
    let start = log.len();
    for bytes in [stderr, stdout] {
        let text = String::from_utf8_lossy(bytes);
        for line in text.rsplit(['\r', '\n']).map(str::trim) {
            if line.is_empty() || line.len() > MAX_LOG {
                continue;
            }
            let mut clean: String = line.chars().filter(|c| !c.is_control()).collect();
            let lower = clean.to_ascii_lowercase();
            if [
                "password",
                "passphrase",
                "authorization",
                "token",
                "cookie",
                "secret",
                "api_key",
                "apikey",
                "api-key",
                "private key",
                "bearer ",
                "://",
            ]
            .iter()
            .any(|word| lower.contains(word))
                || clean.split_whitespace().any(|word| {
                    // Retain package versions (openssl@3) and requirements
                    // (>= 13) while suppressing email and variable assignments.
                    word.split_once('@')
                        .is_some_and(|(_, host)| !host.starts_with(|c: char| c.is_ascii_digit()))
                        || word.split_once('=').is_some_and(|(name, _)| {
                            name.ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                        })
                })
            {
                continue;
            }
            clean.push('\n');
            if log.len() + clean.len() > budget {
                return;
            }
            log.insert_str(start, &clean);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use std::time::{Duration, Instant};

    // Use this test binary as a deterministic child on every platform. No
    // fixture ever looks up or starts the machine's actual package manager.
    fn fixture(mode: &str) -> Command {
        let mut cmd = command(env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "media_tools::installer::tests::installer_fixture",
            "--ignored",
            "--nocapture",
        ])
        .env("INSTALLER_FIXTURE", mode);
        cmd
    }

    #[test]
    #[ignore = "subprocess fixture only"]
    fn installer_fixture() {
        match env::var("INSTALLER_FIXTURE").as_deref() {
            Ok("success") => println!("Manager finished"),
            Ok("failure") => {
                eprintln!("{}", "更新\n".repeat(15_000));
                eprintln!("API_TOKEN=hidden\nhttps://user:hidden@example.invalid");
                eprintln!("Error: outdated package manager");
                std::process::exit(3);
            }
            Ok("wait") => {
                std::fs::write(env::var_os("STARTED").unwrap(), []).unwrap();
                thread::sleep(Duration::from_secs(30));
            }
            _ => {}
        }
    }

    #[test]
    fn macports_is_terminal_only() {
        let cancel = AtomicBool::new(false);
        assert_eq!(
            install_command(Some("port"), true),
            Some("sudo port install ffmpeg")
        );
        for retry in [false, true] {
            assert!(run_installer("port", retry, &cancel).is_err());
            assert!(run_steps("port", retry, &cancel, |_| panic!("elevated command")).is_err());
        }
    }

    #[test]
    fn install_commands_are_fixed_and_architecture_specific() {
        assert_eq!(install_command(None, false), None);
        assert_eq!(install_command(Some("winget.exe"), true), None);
        assert_eq!(
            install_command(Some("brew"), true),
            Some("brew install ffmpeg")
        );
        assert_eq!(
            install_command(Some("winget"), false),
            Some("winget install --id Gyan.FFmpeg --exact --source winget --disable-interactivity")
        );
        assert_eq!(
            install_command(Some("winget"), true),
            Some(
                "winget install --id BtbN.FFmpeg.GPL --exact --source winget --architecture arm64 --disable-interactivity"
            )
        );
    }

    #[test]
    fn only_retry_updates_sources_and_update_failure_stops_installation() {
        let cancel = AtomicBool::new(false);
        for (manager, update) in [
            ("brew", "brew update"),
            (
                "winget",
                "winget source update --name winget --disable-interactivity",
            ),
        ] {
            let install = install_command(Some(manager), cfg!(target_arch = "aarch64")).unwrap();
            for retry in [false, true] {
                let mut attempts = Vec::new();
                let error = run_steps(manager, retry, &cancel, |line| {
                    attempts.push(line);
                    fixture("failure")
                })
                .unwrap_err();
                assert_eq!(attempts, [if retry { update } else { install }]);
                assert!(error.contains("Error: outdated package manager"));
                assert!(!error.contains("hidden"));
                assert!(error.len() <= MAX_LOG);
            }
            let mut attempts = Vec::new();
            let log = run_steps(manager, true, &cancel, |line| {
                attempts.push(line);
                fixture("success")
            })
            .unwrap();
            assert_eq!(attempts, [update, install]);
            assert_eq!(log.matches("Manager finished").count(), 2);
        }
    }

    #[test]
    fn failed_install_after_an_update_preserves_both_steps_and_the_error() {
        let mut error = run_steps("brew", true, &AtomicBool::new(false), |line| {
            fixture(if line == "brew update" {
                "success"
            } else {
                "failure"
            })
        })
        .unwrap_err();
        assert!(error.contains("brew update"));
        assert!(error.contains("Manager finished"));
        assert!(error.contains("brew install ffmpeg"));
        assert!(error.contains("Error: outdated package manager"));
        assert!(error.len() <= MAX_LOG);

        error.clear();
        append_diagnostics(
            &mut error,
            b"Error: openssl@3 requires macOS >= 13",
            b"ENV_VAR=hidden\nuser@example.invalid",
            MAX_LOG,
        );
        assert_eq!(error, "Error: openssl@3 requires macOS >= 13\n");
    }

    #[test]
    fn cancellation_interrupts_a_live_update_and_skips_installation() {
        let cancel = AtomicBool::new(false);
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("started");
        thread::scope(|scope| {
            let worker = scope.spawn(|| {
                run_steps("brew", true, &cancel, |line| {
                    assert_eq!(line, "brew update");
                    let mut cmd = fixture("wait");
                    cmd.env("STARTED", &marker);
                    cmd
                })
            });
            let deadline = Instant::now() + Duration::from_secs(8);
            while !marker.exists() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            let started = Instant::now();
            cancel.store(true, Ordering::Release);
            assert!(marker.exists());
            assert!(worker.join().unwrap().unwrap_err().contains("cancelled"));
            assert!(started.elapsed() < Duration::from_secs(3));
        });
    }
}
