use super::*;
use folder::media_tools;

// WinGet requires Windows 10 version 1809. Read the host build on the
// discovery worker, independent of the browser user agent and OS language.
#[cfg(windows)]
fn windows_build() -> Option<u32> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    use windows_sys::core::w;

    let mut buffer = [0_u16; 32];
    let mut bytes = std::mem::size_of_val(&buffer) as u32;
    // SAFETY: Both input strings are terminated, and bytes is the size of
    // the writable output buffer. No handles are acquired by the caller.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if result != 0 {
        return None;
    }
    let end = buffer.iter().position(|ch| *ch == 0)?;
    String::from_utf16(&buffer[..end]).ok()?.parse().ok()
}

#[cfg(not(windows))]
fn windows_build() -> Option<u32> {
    None
}

enum ToolAction {
    Check,
    Choose(PathBuf),
    Install { manager: &'static str, retry: bool },
}

impl Controller {
    pub(crate) fn check_media_tools(
        &mut self,
        selected: Option<PathBuf>,
        refresh: bool,
        repaint: &Repaint,
    ) -> Result<(), String> {
        self.start_media_check(
            selected.map_or(ToolAction::Check, ToolAction::Choose),
            refresh,
            repaint,
        )
    }

    pub(crate) fn install_media_tools(
        &mut self,
        retry: bool,
        repaint: &Repaint,
    ) -> Result<(), String> {
        // The UI only specifies the operation. Neither paths, package names nor
        // command arguments come from the renderer or a media project.
        let manager = self
            .model
            .media_package_manager
            .ok_or("请先重新检测视频工具")?;
        if !matches!(manager, "brew" | "winget")
            || self.model.media_tools_error.is_none()
            || retry
                != matches!(
                    self.model.install_status,
                    InstallStatus::Failed | InstallStatus::Support
                )
        {
            return Err("请先重新检测视频工具".into());
        }
        self.start_media_check(ToolAction::Install { manager, retry }, true, repaint)
    }

    fn start_media_check(
        &mut self,
        action: ToolAction,
        refresh: bool,
        repaint: &Repaint,
    ) -> Result<(), String> {
        self.organization_guard()?;
        if self.tools_job.is_some() {
            return Err("正在检查视频工具，请稍候".into());
        }
        if self.export_job.is_some() {
            return Err("请先完成或取消视频导出".into());
        }
        if refresh {
            self.stop_playback();
            self.stop_idle_proxy();
            self.model.autoplay_pending = false;
        }
        if let ToolAction::Install { retry, .. } = action {
            self.model.install_status = if retry {
                InstallStatus::Retrying
            } else {
                InstallStatus::Installing
            };
        }
        self.model.media_tools_checking = true;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let sender = self.worker_sender.clone();
        let repaint = repaint.clone();
        let worker = thread::spawn(move || {
            let mut install_log = None;
            let config = media_tools::validated_config_path();
            let invalid_config = config.is_err();
            let result = config.and_then(|config| match action {
                ToolAction::Choose(path) => media_tools::configure(&config, &path, &worker_cancel),
                ToolAction::Check => media_tools::check(&config, &worker_cancel),
                ToolAction::Install { manager, retry } => {
                    // A manual install may already have completed since the dialog opened.
                    if media_tools::check(&config, &worker_cancel).is_ok() {
                        return Ok(());
                    }
                    let output = media_tools::run_installer(manager, retry, &worker_cancel);
                    install_log = Some(output.unwrap_or_else(|error| error));
                    // A successful installer can still be missing ffplay, or an
                    // explicit override may be pointing at another installation.
                    media_tools::check(&config, &worker_cancel)
                }
            });
            let needs_setup =
                !invalid_config && result.is_err() && !worker_cancel.load(Ordering::Relaxed);
            let package_manager = if needs_setup {
                media_tools::package_manager()
            } else {
                None
            };
            let _ = sender.send(WorkerResult::MediaTools {
                windows_build: if needs_setup && package_manager.is_none() {
                    windows_build()
                } else {
                    None
                },
                refresh,
                invalid_config,
                result,
                package_manager,
                install_log,
            });
            repaint.request_repaint();
        });
        self.tools_job = Some(VideoExportJob { cancel, worker });
        Ok(())
    }

    // A manual recheck follows the same recovery path as an in-app install.
    // Only an explicit retry may update the package manager. Retain at most
    // two attempts for the current owner session, never in a project or file.
    pub(super) fn finish_media_check(
        &mut self,
        refresh: bool,
        result: Result<(), String>,
        manager: Option<&'static str>,
        output: Option<String>,
    ) {
        let model = &mut self.model;
        model.media_tools_checking = false;
        let manager_changed = model.media_package_manager != manager;
        model.media_package_manager = manager;
        if let Err(error) = &result
            && refresh
            && model.media_tools_error.is_some()
            && model.install_status != InstallStatus::Configuration
            && !(manager_changed && manager.is_some() && output.is_none())
        {
            let previous = model.install_log.as_deref().unwrap_or_default();
            let attempt = output.as_deref().unwrap_or("Manual FFmpeg check");
            let mut report = format!(
                "Folder DIT {} · {} {}\n{}\n{error}",
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS,
                std::env::consts::ARCH,
                attempt.trim(),
            );
            // Put the retry outcome in the visible part of a short editor.
            const BREAK: &str = "\n---\n";
            report.truncate(report.floor_char_boundary(6144));
            if !previous.is_empty() {
                report.push_str(BREAK);
                report.push_str(
                    previous
                        .split_once(BREAK)
                        .map_or(previous, |(latest, _)| latest),
                );
            }
            model.install_log = Some(report);
            model.install_status = match model.install_status {
                InstallStatus::Idle | InstallStatus::Installing if manager.is_some() => {
                    InstallStatus::Failed
                }
                _ => InstallStatus::Support,
            };
        } else {
            model.install_log = None;
            model.install_status = InstallStatus::Idle;
        }
        model.media_tools_error = result.err();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_manager_then_failed_install_and_retry_offer_support_until_verified() {
        let mut host = Controller::default();
        let missing = Err("ffplay missing".to_string());
        host.finish_media_check(false, missing.clone(), None, None);
        host.finish_media_check(true, missing.clone(), Some("brew"), None);
        assert_eq!(host.model.install_status, InstallStatus::Idle);
        host.model.install_status = InstallStatus::Installing;
        host.finish_media_check(
            true,
            missing.clone(),
            Some("brew"),
            Some("brew outdated".into()),
        );
        assert_eq!(host.model.install_status, InstallStatus::Failed);
        host.model.install_status = InstallStatus::Retrying;
        host.finish_media_check(
            true,
            missing.clone(),
            Some("brew"),
            Some("update failed".into()),
        );
        assert_eq!(host.model.install_status, InstallStatus::Support);
        let log = host.model.install_log.as_deref().unwrap();
        assert!(
            log.contains("brew outdated")
                && log.contains("update failed")
                && log.contains("ffplay missing")
        );
        host.finish_media_check(true, missing, Some("brew"), Some("错误".repeat(8192)));
        assert!(host.model.install_log.as_ref().unwrap().len() <= 2 * 6144 + 5);
        host.finish_media_check(true, Ok(()), None, None);
        assert_eq!(host.model.install_status, InstallStatus::Idle);
        assert!(host.model.install_log.is_none() && host.model.media_tools_error.is_none());
    }

    #[test]
    fn manual_terminal_recheck_offers_update_before_requesting_log() {
        let mut host = Controller::default();
        for (refresh, expected) in [
            (false, InstallStatus::Idle),
            (true, InstallStatus::Failed),
            (true, InstallStatus::Support),
        ] {
            host.finish_media_check(refresh, Err("missing".into()), Some("port"), None);
            assert_eq!(host.model.install_status, expected);
        }
    }
}
