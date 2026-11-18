//! Loopback owner browser host with an explicit, restricted private-LAN guest
//! listener. Native dialogs stay here; application actions travel over a private
//! child-process JSONL pipe to the existing controller.
mod bridge;
mod guest;
mod host;
mod http;
#[cfg(all(
    feature = "gpui-desktop",
    any(target_os = "macos", target_os = "windows")
))]
pub(crate) mod native;
mod process;
mod sharing;

use bridge::Bridge;
use host::Host;
use serde_json::json;
use std::process::Command;
use std::sync::{atomic::Ordering, mpsc};
use std::time::Duration;

mod assets {
    include!(concat!(env!("OUT_DIR"), "/browser_assets.rs"));
}

pub(crate) struct NativeAction {
    pub(crate) name: String,
    pub(crate) language: folder::appearance::Language,
    pub(crate) use_project: bool,
    pub(crate) generation: Option<u64>,
    pub(crate) selection: Option<serde_json::Value>,
    pub(crate) reply: mpsc::SyncSender<Result<bool, String>>,
}

pub(crate) fn run(auto_open: bool, project: Option<std::path::PathBuf>) -> Result<(), String> {
    let host = Host::start(project, false)?;
    let bridge = &host.bridge;
    let receiver = host.actions.as_ref().unwrap();
    let url = host.url();
    println!("Folder DIT: {url}");
    if auto_open && let Err(error) = open_browser(&url) {
        eprintln!("无法自动打开浏览器：{error}。请打开上面的本地地址。");
    }

    while !bridge.stopping.load(Ordering::Relaxed) {
        match receiver.recv_timeout(Duration::from_millis(50)) {
            Ok(action) => {
                initialize_native_dialogs();
                let result = native_action(bridge, &action, rfd::FileDialog::new());
                let _ = action.reply.send(result);
                bridge.touch();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        pump_native_events();
    }
    Ok(())
}

pub(super) fn session_token() -> Result<String, String> {
    let mut random = [0u8; 32];
    getrandom::fill(&mut random).map_err(|error| format!("无法生成会话令牌：{error}"))?;
    Ok(random.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn native_action(
    bridge: &Bridge,
    action: &NativeAction,
    dialog: rfd::FileDialog,
) -> Result<bool, String> {
    let root = native_action_root(bridge);
    let selected = prepare_native_action(bridge, action)
        .and_then(|()| pick_native_path(action, root.as_deref(), dialog));
    finish_native_action(bridge, action, root.as_deref(), selected)
}

type NativePath = (&'static str, Option<std::path::PathBuf>);

fn native_action_root(bridge: &Bridge) -> Option<String> {
    bridge
        .state()
        .and_then(|state| state["projectRoot"].as_str().map(String::from))
}

fn prepare_native_action(bridge: &Bridge, action: &NativeAction) -> Result<(), String> {
    bridge.command_scoped(json!({"type":"dialog", "open":true}), action.generation)?;
    if action.name == "chooseProxyLocation" {
        bridge.command(json!({"type":"open_proxy_dialog"}))?;
    }
    if action.name == "exportRange"
        && !bridge
            .state()
            .is_some_and(|state| state["preview"]["canExport"] == true)
    {
        return Err("请先设置有效的 I / O 范围".into());
    }
    Ok(())
}

// This is the only part of a native action that needs the UI thread.
fn pick_native_path(
    action: &NativeAction,
    root: Option<&str>,
    dialog: rfd::FileDialog,
) -> Result<NativePath, String> {
    let title = |chinese, english| {
        if action.language == folder::appearance::Language::English {
            english
        } else {
            chinese
        }
    };
    let dialog = if let Some(root) = root {
        dialog.set_directory(root)
    } else {
        dialog
    };
    let (kind, path) = match action.name.as_str() {
        "chooseMediaTools" => (
            "media_tools_location",
            dialog
                .set_title(title(
                    "选择 ffmpeg（同目录需有 ffprobe 与 ffplay）",
                    "Choose ffmpeg (ffprobe and ffplay must be in the same folder)",
                ))
                .pick_file(),
        ),
        "chooseProject" => (
            "open_project",
            dialog
                .set_title(title("选择项目文件夹", "Choose project folder"))
                .pick_folder(),
        ),
        "chooseProxyLocation" => {
            if action.use_project {
                ("proxy_location", root.map(std::path::PathBuf::from))
            } else {
                (
                    "proxy_location",
                    dialog
                        .set_title(title("选择代理缓存位置", "Choose proxy cache location"))
                        .pick_folder(),
                )
            }
        }
        "importDatabase" => (
            "import_database",
            dialog
                .set_title(title("导入项目数据库", "Import project database"))
                .add_filter("Project metadata", &["lbug", "sqlite3", "sqlite", "db"])
                .pick_file(),
        ),
        "importPreset" => (
            "import_preset",
            dialog
                .set_title(title("导入标签预设", "Import tag preset"))
                .add_filter("JSON", &["json"])
                .pick_file(),
        ),
        "exportPreset" => (
            "export_preset",
            dialog
                .set_title(title("导出标签预设", "Export tag preset"))
                .add_filter("JSON", &["json"])
                .set_file_name("folder-dit-tags.json")
                .save_file(),
        ),
        "exportDatabase" => (
            "export_database",
            dialog
                .set_title(title("导出项目数据库", "Export project database"))
                .add_filter("LadybugDB", &["lbug"])
                .set_file_name("project.lbug")
                .save_file(),
        ),
        "exportRange" => (
            "export_range",
            dialog
                .set_title(title("导出选中范围", "Export selected range"))
                .add_filter("MP4", &["mp4"])
                .set_file_name("clip.mp4")
                .save_file(),
        ),
        _ => return Err("未知的本地操作".into()),
    };
    Ok((kind, path))
}

fn finish_native_action(
    bridge: &Bridge,
    action: &NativeAction,
    root: Option<&str>,
    selected: Result<NativePath, String>,
) -> Result<bool, String> {
    let result = (|| {
        let (kind, path) = selected?;
        if let Some(path) = path {
            // The dialog guard already excludes collaborator edits. Serialize
            // final dispatch with snapshots so its acknowledgement/revision and
            // synchronized state are published together, just like HTTP edits.
            let _serial = bridge.command_gate.lock().unwrap();
            // A save result must never be redirected to a different project.
            let current = bridge
                .state()
                .and_then(|state| state["projectRoot"].as_str().map(String::from));
            if kind != "open_project" && current.as_deref() != root {
                return Err("项目已改变，请重新选择".into());
            }
            bridge.command_guarded(
                json!({"type":kind,"path":path}),
                action.generation,
                action.selection.clone(),
            )?;
            return Ok(true);
        }
        Ok(false)
    })();
    let _ = bridge.command(json!({"type":"dialog", "open":false}));
    result
}

#[cfg(target_os = "macos")]
static NATIVE_INITIALIZED: std::sync::Once = std::sync::Once::new();

fn initialize_native_dialogs() {
    #[cfg(target_os = "macos")]
    {
        // Unlike the old winit/egui view, the browser host has no NSApplication
        // event-loop bootstrap. Complete AppKit launch before asking rfd to run
        // a modal panel so macOS can activate it and serve accessibility events.
        NATIVE_INITIALIZED.call_once(|| {
            let main =
                objc2::MainThreadMarker::new().expect("native dialogs run on the main thread");
            let app = objc2_app_kit::NSApplication::sharedApplication(main);
            app.setActivationPolicy(objc2_app_kit::NSApplicationActivationPolicy::Regular);
            app.finishLaunching();
        });
        let main = objc2::MainThreadMarker::new().expect("native dialogs run on the main thread");
        objc2_app_kit::NSApplication::sharedApplication(main).activate();
    }
}

fn pump_native_events() {
    #[cfg(target_os = "macos")]
    if NATIVE_INITIALIZED.is_completed() {
        objc2::rc::autoreleasepool(|_| {
            let main =
                objc2::MainThreadMarker::new().expect("native events run on the main thread");
            let app = objc2_app_kit::NSApplication::sharedApplication(main);
            // A short first wait lets AppKit service run-loop sources even when
            // no input event is queued. Bound draining so HTTP actions stay live.
            let deadline = objc2_foundation::NSDate::dateWithTimeIntervalSinceNow(0.005);
            for index in 0..32 {
                let event = app.nextEventMatchingMask_untilDate_inMode_dequeue(
                    objc2_app_kit::NSEventMask::Any,
                    if index == 0 { Some(&deadline) } else { None },
                    // Apple's exported, immutable default run-loop mode.
                    unsafe { objc2_foundation::NSDefaultRunLoopMode },
                    true,
                );
                let Some(event) = event else { break };
                app.sendEvent(&event);
            }
            app.updateWindows();
        });
    }
}

fn open_browser(url: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut command = Command::new("open");
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = Command::new("rundll32.exe");
        command.arg("url.dll,FileProtocolHandler");
        command
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut command = Command::new("xdg-open");
    let status = command
        .arg(url)
        .status()
        .map_err(|error| error.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(status.to_string())
    }
}
