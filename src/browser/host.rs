//! Shared owner/guest service lifetime, independent of the owner's view.
use super::{NativeAction, assets, bridge::Bridge, http, session_token};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

pub(super) struct Host {
    pub bridge: Arc<Bridge>,
    pub actions: Option<mpsc::Receiver<NativeAction>>,
    #[cfg(all(
        feature = "gpui-desktop",
        any(target_os = "macos", target_os = "windows")
    ))]
    pub sender: mpsc::SyncSender<NativeAction>,
    listener: Option<JoinHandle<()>>,
    supervisor: Option<JoinHandle<()>>,
    finished: Arc<AtomicBool>,
}

impl Host {
    pub fn start(project: Option<PathBuf>, native_window: bool) -> Result<Self, String> {
        if assets::ASSETS.is_empty() {
            return Err("尚未构建界面。请先运行 npm ci && npm run build。".into());
        }
        let server = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        server.set_nonblocking(true).map_err(|e| e.to_string())?;
        let origin = format!("http://{}", server.local_addr().map_err(|e| e.to_string())?);
        let bridge = Bridge::start(origin, session_token()?)?;
        if let Some(path) = project
            && let Err(error) = bridge.command(json!({"type":"open_project", "path":path}))
        {
            bridge.shutdown();
            return Err(error);
        }
        let shutdown = Arc::clone(&bridge);
        if let Err(error) =
            ctrlc::set_handler(move || shutdown.stopping.store(true, Ordering::Relaxed))
        {
            bridge.shutdown();
            return Err(error.to_string());
        }
        let (actions, receiver) = mpsc::sync_channel(4);
        #[cfg(all(
            feature = "gpui-desktop",
            any(target_os = "macos", target_os = "windows")
        ))]
        let sender = actions.clone();
        let http_bridge = Arc::clone(&bridge);
        let listener = std::thread::spawn(move || http::serve(server, http_bridge, actions));
        let finished = Arc::new(AtomicBool::new(false));
        let main_finished = Arc::clone(&finished);
        let supervised = Arc::clone(&bridge);
        let supervisor = std::thread::spawn(move || {
            let mut failure_cleaned = false;
            loop {
                if owner_expired(
                    native_window,
                    Instant::now(),
                    *supervised.last_seen.lock().unwrap(),
                    *supervised.disconnect_at.lock().unwrap(),
                ) {
                    supervised.stopping.store(true, Ordering::Relaxed);
                }
                if !failure_cleaned && supervised.has_failed() {
                    // A native owner cannot recover its view without the IPC
                    // backend. Wake the UI shutdown path and retain the forced
                    // exit deadline for native file dialogs blocking that path.
                    if native_window {
                        supervised.stopping.store(true, Ordering::Relaxed);
                    }
                    supervised.shutdown();
                    failure_cleaned = true;
                }
                if supervised.stopping.load(Ordering::Relaxed) {
                    supervised.shutdown();
                    // Even an open native modal must not outlive backend cleanup.
                    for _ in 0..20 {
                        if main_finished.load(Ordering::Relaxed) {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    std::process::exit(0);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        Ok(Self {
            bridge,
            actions: Some(receiver),
            #[cfg(all(
                feature = "gpui-desktop",
                any(target_os = "macos", target_os = "windows")
            ))]
            sender,
            listener: Some(listener),
            supervisor: Some(supervisor),
            finished,
        })
    }

    pub fn url(&self) -> String {
        format!("{}/#token={}", self.bridge.origin, self.bridge.token)
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.bridge.stopping.store(true, Ordering::Relaxed);
        self.bridge.shutdown();
        if let Some(listener) = self.listener.take() {
            let _ = listener.join();
        }
        self.finished.store(true, Ordering::Relaxed);
        if let Some(supervisor) = self.supervisor.take() {
            let _ = supervisor.join();
        }
    }
}

fn owner_expired(
    native_window: bool,
    now: Instant,
    last_seen: Instant,
    disconnect: Option<Instant>,
) -> bool {
    // A minimized native window or browser page reload must not stop the native host.
    !native_window
        && (now.duration_since(last_seen) > Duration::from_secs(180)
            || disconnect.is_some_and(|deadline| now >= deadline))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_lifetime_survives_missing_heartbeats_and_page_disconnect() {
        let start = Instant::now();
        let now = start + Duration::from_secs(181);
        assert!(!owner_expired(true, now, start, Some(start)));
        assert!(owner_expired(false, now, start, None));
        assert!(owner_expired(false, start, start, Some(start)));
        assert!(!owner_expired(false, start, start, None));
    }
}
