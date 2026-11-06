//! Loopback owner browser host with an explicit, restricted private-LAN guest
//! listener. Native dialogs stay here; application actions travel over a private
//! child-process JSONL pipe to the existing controller.
mod bridge;
mod guest;
mod http;
mod process;
mod sharing;

use bridge::Bridge;
use serde_json::json;
use std::process::Command;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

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
    if assets::ASSETS.is_empty() {
        return Err("尚未构建浏览器界面。请先运行 npm ci && npm run build。".into());
    }
    let server = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    server
        .set_nonblocking(true)
        .map_err(|error| error.to_string())?;
    let address = server.local_addr().map_err(|error| error.to_string())?;
    let origin = format!("http://{address}");
    let token = session_token()?;
    let bridge = Bridge::start(origin.clone(), token.clone())?;
    if let Some(path) = project
        && let Err(error) = bridge.command(json!({"type":"open_project", "path":path}))
    {
        bridge.shutdown();
        return Err(error);
    }
    let shutdown = Arc::clone(&bridge);
    if let Err(error) = ctrlc::set_handler(move || shutdown.stopping.store(true, Ordering::Relaxed))
    {
        bridge.shutdown();
        return Err(error.to_string());
    }
    let (actions, receiver) = mpsc::sync_channel(4);
    let http_bridge = Arc::clone(&bridge);
    let listener = std::thread::spawn(move || http::serve(server, http_bridge, actions));
    let main_finished = Arc::new(AtomicBool::new(false));
    let finished = Arc::clone(&main_finished);
    let supervised = Arc::clone(&bridge);
    let supervisor = std::thread::spawn(move || {
        let mut failure_cleaned = false;
        loop {
            let now = Instant::now();
            let last_seen = *supervised.last_seen.lock().unwrap();
            let disconnected = *supervised.disconnect_at.lock().unwrap();
            if now.duration_since(last_seen) > Duration::from_secs(180)
                || disconnected.is_some_and(|time| now >= time)
            {
                supervised.stopping.store(true, Ordering::Relaxed);
            }
            if !failure_cleaned && supervised.has_failed() {
                supervised.shutdown();
                failure_cleaned = true;
            }
            if supervised.stopping.load(Ordering::Relaxed) {
                supervised.shutdown();
                // rfd's native modal loop may keep the main thread blocked.
                // Once Rust workers have stopped, shutdown must still complete.
                for _ in 0..20 {
                    if finished.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                std::process::exit(0);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let url = format!("{origin}/#token={token}");
    println!("Folder DIT: {url}");
    if auto_open && let Err(error) = open_browser(&url) {
        eprintln!("无法自动打开浏览器：{error}。请打开上面的本地地址。");
    }

    while !bridge.stopping.load(Ordering::Relaxed) {
        match receiver.recv_timeout(Duration::from_millis(50)) {
            Ok(action) => {
                let result = native_action(&bridge, &action);
                let _ = action.reply.send(result);
                bridge.touch();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        pump_native_events();
    }
    bridge.stopping.store(true, Ordering::Relaxed);
    bridge.shutdown();
    let _ = listener.join();
    main_finished.store(true, Ordering::Relaxed);
    let _ = supervisor.join();
    Ok(())
}

pub(super) fn session_token() -> Result<String, String> {
    let mut random = [0u8; 32];
    getrandom::fill(&mut random).map_err(|error| format!("无法生成会话令牌：{error}"))?;
    Ok(random.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn native_action(bridge: &Bridge, action: &NativeAction) -> Result<bool, String> {
    initialize_native_dialogs();
    let title = |chinese, english| {
        if action.language == folder::appearance::Language::English {
            english
        } else {
            chinese
        }
    };
    let root = bridge
        .state()
        .and_then(|state| state["projectRoot"].as_str().map(String::from));
    bridge.command_scoped(json!({"type":"dialog", "open":true}), action.generation)?;
    let result = (|| {
        let dialog = rfd::FileDialog::new();
        let dialog = if let Some(root) = &root {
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
                bridge.command(json!({"type":"open_proxy_dialog"}))?;
                if action.use_project {
                    (
                        "proxy_location",
                        root.as_ref().map(std::path::PathBuf::from),
                    )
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
                    .set_title(title("导入 SQLite", "Import SQLite"))
                    .add_filter("SQLite", &["sqlite3", "sqlite", "db"])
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
                    .set_title(title("导出 SQLite", "Export SQLite"))
                    .add_filter("SQLite", &["sqlite3"])
                    .set_file_name("tags.sqlite3")
                    .save_file(),
            ),
            "exportRange" => {
                if !bridge
                    .state()
                    .is_some_and(|state| state["preview"]["canExport"] == true)
                {
                    return Err("请先设置有效的 I / O 范围".into());
                }
                (
                    "export_range",
                    dialog
                        .set_title(title("导出选中范围", "Export selected range"))
                        .add_filter("MP4", &["mp4"])
                        .set_file_name("clip.mp4")
                        .save_file(),
                )
            }
            _ => return Err("未知的本地操作".into()),
        };
        if let Some(path) = path {
            // The dialog guard already excludes collaborator edits. Serialize
            // final dispatch with snapshots so its acknowledgement/revision and
            // synchronized state are published together, just like HTTP edits.
            let _serial = bridge.command_gate.lock().unwrap();
            // A save result must never be redirected to a different project.
            let current = bridge
                .state()
                .and_then(|state| state["projectRoot"].as_str().map(String::from));
            if kind != "open_project" && current != root {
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
