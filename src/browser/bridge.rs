use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

const MAX_EVENT_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
struct ProjectScope {
    root: String,
    generation: u64,
}

#[derive(Default)]
pub(super) struct Events {
    revision: u64,
    map_revision: u64,
    state: Option<(u64, Value)>,
    images: VecDeque<(u64, Value)>,
    error: Option<String>,
}

impl Events {
    fn current_state(&self) -> Option<&(u64, Value)> {
        self.state.as_ref().filter(|_| self.error.is_none())
    }

    fn state_revision(&self) -> u64 {
        // A failed bridge withholds data, but its ordering watermark must not
        // move backwards and allow an older in-flight response to become fresh.
        self.state.as_ref().map_or(0, |(revision, _)| *revision)
    }

    fn snapshot(&self) -> Value {
        let state = self.current_state();
        json!({
            "stateRevision": self.state_revision(),
            "state": state.map(|(_, state)| state),
        })
    }

    fn project_scope(&self) -> Option<ProjectScope> {
        let (_, state) = self.state.as_ref()?;
        Some(ProjectScope {
            root: state["projectRoot"].as_str()?.to_owned(),
            generation: state["projectGeneration"].as_u64()?,
        })
    }

    fn changes_project(&self, value: &Value) -> bool {
        value["event"] == "state"
            && self.state.as_ref().is_some_and(|(_, previous)| {
                previous["projectRoot"] != value["state"]["projectRoot"]
                    || previous["projectGeneration"] != value["state"]["projectGeneration"]
            })
    }

    pub(super) fn accept(&mut self, value: Value) {
        if self.error.is_some() {
            return;
        }
        self.revision += 1;
        if value["event"] == "state" {
            // The controller advances mapRevision when media/metadata changes.
            // Playback events need only scalar comparisons, never an items scan.
            if self.state.as_ref().is_none_or(|(_, previous)| {
                [
                    "projectRoot",
                    "projectGeneration",
                    "selected",
                    "mapRevision",
                ]
                .iter()
                .any(|key| previous[key] != value["state"][key])
            }) {
                self.map_revision = self.revision;
            }
            if self.state.as_ref().is_some_and(|(_, previous)| {
                previous["projectGeneration"] != value["state"]["projectGeneration"]
            }) {
                self.images.retain(|(_, image)| {
                    image["projectGeneration"] == value["state"]["projectGeneration"]
                });
            }
            self.state = Some((self.revision, value["state"].clone()));
        } else if value["event"] == "image" {
            self.images.retain(|(_, old)| {
                !(old["target"] == value["target"]
                    && (value["target"] == "preview" || old["index"] == value["index"]))
            });
            self.images.push_back((self.revision, value));
            while self.images.len() > 256 {
                self.images.pop_front();
            }
        }
    }

    pub(super) fn since(&self, after: u64) -> Value {
        json!({
            "revision": self.revision,
            "stateRevision": self.state_revision(),
            "state": self.current_state().filter(|(revision, _)| *revision > after).map(|(_, state)| state),
            "images": self.images.iter().filter(|(revision, _)| self.error.is_none() && *revision > after).map(|(_, image)| image).collect::<Vec<_>>(),
            "error": self.error,
        })
    }
}

type RawReply = (Result<Value, String>, u64);
type Reply = mpsc::SyncSender<RawReply>;

#[derive(Clone, Copy)]
pub(super) enum ResponseKind {
    Snapshot,
    Poll(u64),
    Session,
}

fn capture_response(
    events: &Mutex<Events>,
    kind: ResponseKind,
    session: impl FnOnce() -> Value,
) -> Value {
    // The reader revokes invitations under this same events -> sharing order.
    // Keep its transition out of the whole state/version/session capture.
    let events = events.lock().unwrap();
    let mut value = match kind {
        ResponseKind::Snapshot => events.snapshot(),
        ResponseKind::Poll(after) => events.since(after),
        ResponseKind::Session => json!({"stateRevision":events.state_revision()}),
    };
    let mut session = session();
    if matches!(kind, ResponseKind::Session) {
        session["stateRevision"] = value["stateRevision"].take();
        session
    } else {
        value["session"] = session;
        value
    }
}

fn publish_sharing<T>(
    events: &Mutex<Events>,
    sharing: &Mutex<Option<T>>,
    stopping: &AtomicBool,
    expected: &ProjectScope,
    activate: impl FnOnce() -> Result<T, String>,
    revoke: impl FnOnce(&T),
) -> Result<Option<T>, String> {
    // Match the reader's events -> sharing lock order. Keep validation,
    // activation and publication together; never publish an inactive candidate.
    let events = events.lock().unwrap();
    let mut sharing = sharing.lock().unwrap();
    if let Some(error) = &events.error {
        return Err(error.clone());
    }
    if stopping.load(Ordering::Acquire) {
        return Err("共享已停止".into());
    }
    if events.project_scope().as_ref() != Some(expected) {
        return Err("项目或素材列表已更新，请等待界面刷新后重试".into());
    }
    let previous = sharing.replace(activate()?);
    if let Some(previous) = &previous {
        // Removed tokens must already be inactive when the reader can publish
        // another generation; it only sees the newly installed listener.
        revoke(previous);
    }
    // Return the previous listener so it is joined only after both locks drop.
    Ok(previous)
}

pub(super) struct Bridge {
    pub(super) origin: String,
    pub(super) token: String,
    pub(super) stopping: AtomicBool,
    pub(super) requests: AtomicUsize,
    pub(super) guest_requests: AtomicUsize,
    pub(super) last_seen: Mutex<Instant>,
    pub(super) disconnect_at: Mutex<Option<Instant>>,
    pub(super) dialog_open: AtomicBool,
    pub(super) sharing: Mutex<Option<super::sharing::Sharing>>,
    pub(super) local_addresses: Mutex<super::sharing::LocalAddresses>,
    pub(super) command_gate: Mutex<()>,
    pub(super) command_revision: AtomicU64,
    command_lock: Mutex<()>,
    events: Mutex<Events>,
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, Reply>>,
    input: Mutex<Option<ChildStdin>>,
    child: Mutex<Child>,
    process_tree: super::process::ProcessTree,
}

impl Bridge {
    pub(super) fn start_sharing(
        self: &Arc<Self>,
        address: &str,
        actions: mpsc::SyncSender<super::NativeAction>,
    ) -> Result<(), String> {
        let expected = self
            .events
            .lock()
            .unwrap()
            .project_scope()
            .ok_or("请先打开要共享的项目")?;
        let prepared = super::sharing::PreparedSharing::bind(address)?;
        let previous = publish_sharing(
            &self.events,
            &self.sharing,
            &self.stopping,
            &expected,
            || prepared.start(Arc::clone(self), actions),
            |previous| previous.active.store(false, Ordering::Release),
        )?;
        drop(previous);
        Ok(())
    }

    pub(super) fn start(origin: String, token: String) -> Result<Arc<Self>, String> {
        let executable = std::env::current_exe().map_err(|error| error.to_string())?;
        let mut command = Command::new(executable);
        command
            .arg("ipc")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        let mut child = command
            .spawn()
            .map_err(|error| format!("无法启动 Rust IPC：{error}"))?;
        let process_tree = match super::process::ProcessTree::attach(&child) {
            Ok(tree) => tree,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        let input = child.stdin.take().ok_or("无法打开 IPC 输入")?;
        let output = child.stdout.take().ok_or("无法打开 IPC 输出")?;
        let bridge = Arc::new(Self {
            origin,
            token,
            stopping: AtomicBool::new(false),
            requests: AtomicUsize::new(0),
            guest_requests: AtomicUsize::new(0),
            last_seen: Mutex::new(Instant::now()),
            disconnect_at: Mutex::new(None),
            dialog_open: AtomicBool::new(false),
            sharing: Mutex::new(None),
            local_addresses: Mutex::new(super::sharing::LocalAddresses::default()),
            command_gate: Mutex::new(()),
            command_revision: AtomicU64::new(0),
            command_lock: Mutex::new(()),
            events: Mutex::new(Events::default()),
            next_id: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            input: Mutex::new(Some(input)),
            child: Mutex::new(child),
            process_tree,
        });
        let reader_bridge = Arc::clone(&bridge);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(output);
            loop {
                let mut line = Vec::new();
                // Take limits allocation even if a malformed child never writes a newline.
                let read = std::io::Read::by_ref(&mut reader)
                    .take(MAX_EVENT_BYTES + 1)
                    .read_until(b'\n', &mut line);
                match read {
                    Ok(0) => break,
                    Ok(_) if line.len() as u64 <= MAX_EVENT_BYTES && line.ends_with(b"\n") => {}
                    _ => {
                        reader_bridge.fail("Rust IPC 输出无效或过大".into());
                        break;
                    }
                }
                let Ok(mut value) = serde_json::from_slice::<Value>(&line) else {
                    reader_bridge.fail("Rust IPC 返回了无效 JSON".into());
                    break;
                };
                if let Some(id) = value["id"].as_u64() {
                    if let Some(reply) = reader_bridge.pending.lock().unwrap().remove(&id) {
                        let result = if value["ok"] == true {
                            Ok(value
                                .as_object_mut()
                                .and_then(|reply| reply.remove("indices"))
                                .unwrap_or(Value::Null))
                        } else {
                            Err(value["error"].as_str().unwrap_or("Rust 操作失败").into())
                        };
                        let state_revision = reader_bridge
                            .events
                            .lock()
                            .unwrap()
                            .state
                            .as_ref()
                            .map_or(0, |(revision, _)| *revision);
                        let _ = reply.send((result, state_revision));
                    }
                } else {
                    let project_changed = {
                        let mut events = reader_bridge.events.lock().unwrap();
                        let changed = events.changes_project(&value);
                        if changed
                            && let Some(sharing) = reader_bridge.sharing.lock().unwrap().as_ref()
                        {
                            // Revoke before publishing a new project/source
                            // generation, including same-folder reopen/rescan.
                            sharing.active.store(false, Ordering::Release);
                        }
                        events.accept(value);
                        changed
                    };
                    if project_changed {
                        // A project/source generation transition revokes the
                        // old invitation; ordinary edits/playback do not.
                        let mut sharing = reader_bridge.sharing.lock().unwrap();
                        if sharing
                            .as_ref()
                            .is_some_and(|sharing| !sharing.active.load(Ordering::Acquire))
                        {
                            sharing.take();
                        }
                    }
                }
            }
            if !reader_bridge.stopping.load(Ordering::Relaxed) {
                reader_bridge.fail("Rust 后端已退出，请关闭应用后重新启动".into());
            }
        });
        Ok(bridge)
    }

    fn fail(&self, message: String) {
        self.events.lock().unwrap().error = Some(message.clone());
        for (_, reply) in self.pending.lock().unwrap().drain() {
            let _ = reply.send((Err(message.clone()), 0));
        }
    }

    pub(super) fn has_failed(&self) -> bool {
        self.events.lock().unwrap().error.is_some()
    }

    pub(super) fn state(&self) -> Option<Value> {
        let events = self.events.lock().unwrap();
        if events.error.is_some() {
            return None;
        }
        events.state.as_ref().map(|(_, state)| state.clone())
    }

    pub(super) fn response(&self, kind: ResponseKind, guest: bool) -> Value {
        // Interface discovery is independent of project state; do it before
        // locking events so network enumeration cannot delay the IPC reader.
        let addresses = super::sharing::addresses(self, guest);
        capture_response(&self.events, kind, || {
            super::sharing::session(self, guest, addresses)
        })
    }

    #[cfg(all(
        feature = "gpui-desktop",
        any(target_os = "macos", target_os = "windows")
    ))]
    pub(super) fn map_snapshot(&self, previous: Option<(u64, u64)>) -> Option<((u64, u64), Value)> {
        // Match command -> events lock order and capture the guard with its
        // state. No state is copied for unchanged projection/command revisions.
        let _serial = self.command_gate.lock().unwrap();
        let events = self.events.lock().unwrap();
        let revision = (
            events.map_revision,
            self.command_revision.load(Ordering::Acquire),
        );
        if previous == Some(revision) {
            return None;
        }
        let mut snapshot = events.snapshot();
        snapshot["session"] = json!({"commandRevision": revision.1});
        Some((revision, snapshot))
    }

    pub(super) fn touch(&self) {
        *self.last_seen.lock().unwrap() = Instant::now();
        *self.disconnect_at.lock().unwrap() = None;
    }

    /// Search is scoped to one projection. It never publishes a state
    /// snapshot or advances the shared edit revision.
    pub(super) fn search_video_map(
        &self,
        mut filters: Value,
        project_generation: u64,
        map_revision: &str,
    ) -> Result<Vec<usize>, String> {
        let fields = filters.as_object_mut().ok_or("搜索条件无效")?;
        let expression = fields.remove("expression");
        let command = json!({"type":"search_video_map", "projectGeneration":project_generation,
            "mapRevision":map_revision, "criteria":filters, "expression":expression});
        let (result, _) = self.raw_command(command, None, None)?;
        serde_json::from_value(result?).map_err(|_| "视频地图搜索结果无效".into())
    }

    pub(super) fn command(&self, command: Value) -> Result<(), String> {
        self.command_scoped(command, None)
    }

    pub(super) fn command_scoped(
        &self,
        command: Value,
        generation: Option<u64>,
    ) -> Result<(), String> {
        self.command_guarded(command, generation, None)
    }

    pub(super) fn command_guarded(
        &self,
        command: Value,
        generation: Option<u64>,
        selection: Option<Value>,
    ) -> Result<(), String> {
        let _serial = self.command_lock.lock().unwrap();
        let synchronize = !matches!(
            command["type"].as_str(),
            Some("snapshot" | "thumbnails" | "preview_width" | "dialog")
        );
        let changes_shared_state = command_changes_shared_state(command["type"].as_str());
        let command_result = match self.raw_command(command, generation, selection) {
            Ok((result, _)) => result.map(|_| ()),
            Err(error) => {
                // A lost acknowledgement leaves the commit outcome unknown.
                self.fail(error.clone());
                return Err(error);
            }
        };
        complete_command(
            &self.command_revision,
            changes_shared_state,
            command_result,
            || {
                if !synchronize {
                    return Ok(());
                }
                let result = self.synchronize_state();
                if let Err(error) = &result {
                    // The controller may already have committed the operation.
                    // Never accept another edit against a cached old snapshot.
                    self.fail(error.clone());
                }
                result
            },
        )
    }

    fn synchronize_state(&self) -> Result<(), String> {
        // Snapshot replies precede their state in the JSONL stream. Wait for
        // that state before releasing the command lock and HTTP command gate.
        let (result, after) = self.raw_command(json!({"type":"snapshot"}), None, None)?;
        result?;
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let events = self.events.lock().unwrap();
            if let Some(error) = &events.error {
                return Err(error.clone());
            }
            if events
                .state
                .as_ref()
                .is_some_and(|(revision, _)| *revision > after)
            {
                return Ok(());
            }
            drop(events);
            if Instant::now() >= deadline {
                return Err("状态同步超时，请关闭应用后重新启动".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn raw_command(
        &self,
        command: Value,
        generation: Option<u64>,
        selection: Option<Value>,
    ) -> Result<RawReply, String> {
        if let Some(error) = self.events.lock().unwrap().error.clone() {
            return Err(error);
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (reply, result) = mpsc::sync_channel(1);
        {
            let mut pending = self.pending.lock().unwrap();
            if pending.len() >= 16 {
                return Err("操作过于频繁，请稍后重试".into());
            }
            pending.insert(id, reply);
        }
        let written = (|| {
            let mut input = self.input.lock().unwrap();
            let input = input.as_mut().ok_or("Rust IPC 已关闭")?;
            serde_json::to_writer(
                &mut *input,
                &json!({"id":id,"command":command,"expectedGeneration":generation,"expectedSelection":selection}),
            )
            .map_err(|error| error.to_string())?;
            input
                .write_all(b"\n")
                .and_then(|_| input.flush())
                .map_err(|error| error.to_string())
        })();
        if let Err(error) = written {
            self.pending.lock().unwrap().remove(&id);
            return Err(error);
        }
        let response = result
            .recv_timeout(Duration::from_secs(30))
            .map_err(|_| "Rust 操作超时，请检查应用状态后再试".to_string());
        self.pending.lock().unwrap().remove(&id);
        response
    }

    pub(super) fn shutdown(&self) {
        self.sharing.lock().unwrap().take();
        // EOF uses the sidecar's normal controller Drop path: cancel exports,
        // stop proxy workers/playback, reap children and save metadata.
        // A stalled pipe writer must not prevent the supervisor reaching its
        // deadline. Killing the process group below also unblocks that writer.
        if let Ok(mut input) = self.input.try_lock() {
            input.take();
        }
        let until = Instant::now() + Duration::from_secs(12);
        let mut child = self.child.lock().unwrap();
        while Instant::now() < until {
            if child.try_wait().ok().flatten().is_some() {
                self.process_tree.terminate();
                return;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        // Last resort for an unresponsive child also terminates its subprocesses.
        self.process_tree.terminate();
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn command_changes_shared_state(kind: Option<&str>) -> bool {
    !matches!(
        kind,
        Some(
            "snapshot"
                | "thumbnails"
                | "preview_width"
                | "dialog"
                | "toggle_preview_mute"
                | "preview_volume"
                | "open_proxy_dialog"
                | "close_proxy_dialog"
                | "finish_onboarding"
        )
    )
}

// A backend acknowledgement and its following snapshot are separate outcomes.
// Record the applied operation even if the snapshot transport subsequently fails.
fn complete_command(
    revision: &AtomicU64,
    changes_shared_state: bool,
    applied: Result<(), String>,
    synchronize: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if changes_shared_state && applied.is_ok() {
        revision.fetch_add(1, Ordering::AcqRel);
    }
    synchronize()?;
    applied
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sharing_events(root: &str, generation: u64) -> Mutex<Events> {
        let mut events = Events::default();
        events.accept(json!({"event":"state","state":{
            "projectRoot":root,"projectGeneration":generation
        }}));
        Mutex::new(events)
    }

    struct TestListener(Arc<AtomicBool>, Option<Arc<AtomicBool>>);
    impl Drop for TestListener {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
            if let Some(dropped) = &self.1 {
                dropped.store(true, Ordering::Release);
            }
        }
    }

    #[test]
    fn sharing_publication_rejects_a_transition_during_preparation() {
        for (root, generation) in [("/media/other", 7), ("/media/project", 8)] {
            let events = sharing_events("/media/project", 7);
            let expected = events.lock().unwrap().project_scope().unwrap();
            let sharing = Mutex::new(None);
            let stopping = AtomicBool::new(false);
            let prepared_alive = Arc::new(AtomicBool::new(true));
            let prepared = TestListener(Arc::clone(&prepared_alive), None);
            let starts = AtomicUsize::new(0);
            // The reader publishes a transition after capture/socket preparation
            // but before publication. No timing or scheduler luck is required.
            events
                .lock()
                .unwrap()
                .accept(json!({"event":"state","state":{
                    "projectRoot":root,"projectGeneration":generation
                }}));
            let result = publish_sharing(
                &events,
                &sharing,
                &stopping,
                &expected,
                || {
                    starts.fetch_add(1, Ordering::Relaxed);
                    Ok(prepared)
                },
                |previous| previous.0.store(false, Ordering::Release),
            );
            assert!(result.is_err());
            assert_eq!(
                starts.load(Ordering::Relaxed),
                0,
                "candidate must never serve"
            );
            assert!(
                !prepared_alive.load(Ordering::Acquire),
                "rejected candidate must close"
            );
            assert!(sharing.lock().unwrap().is_none());
        }
    }

    #[test]
    fn sharing_publication_accepts_same_scope_updates_and_retires_old_listener_outside_locks() {
        let events = sharing_events("/media/project", 7);
        let expected = events.lock().unwrap().project_scope().unwrap();
        let old_active = Arc::new(AtomicBool::new(true));
        let old_dropped = Arc::new(AtomicBool::new(false));
        let sharing = Mutex::new(Some(TestListener(
            Arc::clone(&old_active),
            Some(Arc::clone(&old_dropped)),
        )));
        let stopping = AtomicBool::new(false);
        events
            .lock()
            .unwrap()
            .accept(json!({"event":"state","state":{
                "projectRoot":"/media/project","projectGeneration":7,
                "selected":1,"preview":{"playing":true,"seconds":3.5}
            }}));
        let new_active = Arc::new(AtomicBool::new(false));
        let old = publish_sharing(
            &events,
            &sharing,
            &stopping,
            &expected,
            || {
                assert!(events.try_lock().is_err());
                assert!(sharing.try_lock().is_err());
                new_active.store(true, Ordering::Release);
                Ok(TestListener(Arc::clone(&new_active), None))
            },
            |previous| {
                assert!(events.try_lock().is_err());
                assert!(sharing.try_lock().is_err());
                previous.0.store(false, Ordering::Release);
            },
        )
        .unwrap();
        assert!(events.try_lock().is_ok());
        assert!(sharing.try_lock().is_ok());
        assert!(
            !old_active.load(Ordering::Acquire),
            "old token must be revoked before unlocking"
        );
        assert!(
            !old_dropped.load(Ordering::Acquire),
            "joining waits until after unlocking"
        );
        drop(old);
        assert!(old_dropped.load(Ordering::Acquire));
        assert!(!old_active.load(Ordering::Acquire));
        assert!(new_active.load(Ordering::Acquire));
        assert!(sharing.lock().unwrap().is_some());
    }

    #[test]
    fn sharing_publication_rejects_failed_or_stopping_bridge() {
        for failed in [false, true] {
            let events = sharing_events("/media/project", 7);
            let expected = events.lock().unwrap().project_scope().unwrap();
            let sharing = Mutex::new(None::<TestListener>);
            let stopping = AtomicBool::new(!failed);
            if failed {
                events.lock().unwrap().error = Some("snapshot synchronization failed".into());
            }
            assert!(
                publish_sharing(
                    &events,
                    &sharing,
                    &stopping,
                    &expected,
                    || panic!("failed or stopping bridges must not start serving"),
                    |previous| previous.0.store(false, Ordering::Release),
                )
                .is_err()
            );
            assert!(sharing.lock().unwrap().is_none());
        }
    }

    #[test]
    fn sharing_activation_failure_keeps_existing_invitation() {
        let events = sharing_events("/media/project", 7);
        let expected = events.lock().unwrap().project_scope().unwrap();
        let old_active = Arc::new(AtomicBool::new(true));
        let sharing = Mutex::new(Some(TestListener(Arc::clone(&old_active), None)));
        assert!(
            publish_sharing(
                &events,
                &sharing,
                &AtomicBool::new(false),
                &expected,
                || { Err("thread creation failed".into()) },
                |previous| previous.0.store(false, Ordering::Release),
            )
            .is_err()
        );
        assert!(old_active.load(Ordering::Acquire));
        assert!(sharing.lock().unwrap().is_some());
    }

    #[test]
    fn applied_command_keeps_its_revision_when_snapshot_synchronization_fails() {
        for failure in ["snapshot request failed", "state wait timed out"] {
            let revision = AtomicU64::new(7);
            let result = complete_command(&revision, true, Ok(()), || Err(failure.into()));
            assert_eq!(result.unwrap_err(), failure);
            assert_eq!(revision.load(Ordering::Acquire), 8);
        }
    }

    #[test]
    fn host_audio_and_proxy_dialog_commands_do_not_invalidate_collaborator_edits() {
        let revision = AtomicU64::new(7);
        for kind in [
            "dialog",
            "open_proxy_dialog",
            "close_proxy_dialog",
            "finish_onboarding",
            "toggle_preview_mute",
            "preview_volume",
        ] {
            complete_command(
                &revision,
                command_changes_shared_state(Some(kind)),
                Ok(()),
                || Ok(()),
            )
            .unwrap();
            assert_eq!(revision.load(Ordering::Acquire), 7, "{kind}");
        }
        complete_command(
            &revision,
            command_changes_shared_state(Some("proxy_location")),
            Ok(()),
            || Ok(()),
        )
        .unwrap();
        assert_eq!(revision.load(Ordering::Acquire), 8);
    }

    #[test]
    fn rejected_commands_and_dialog_bookkeeping_do_not_advance_revision() {
        let revision = AtomicU64::new(7);
        assert!(complete_command(&revision, true, Err("stale edit".into()), || Ok(())).is_err());
        assert_eq!(revision.load(Ordering::Acquire), 7);
        complete_command(&revision, false, Ok(()), || Ok(())).unwrap();
        assert_eq!(revision.load(Ordering::Acquire), 7);
        complete_command(&revision, true, Ok(()), || Ok(())).unwrap();
        assert_eq!(revision.load(Ordering::Acquire), 8);
    }

    #[test]
    fn failed_synchronization_withholds_cached_and_late_events() {
        let mut events = Events::default();
        events.accept(json!({"event":"state","state":{"projectGeneration":1}}));
        events.accept(json!({"event":"image","target":"preview","dataUrl":"old"}));
        events.error = Some("synchronization failed".into());
        let revision = events.revision;
        events.accept(json!({"event":"state","state":{"projectGeneration":2}}));
        events.accept(json!({"event":"image","target":"preview","dataUrl":"late"}));
        let poll = events.since(0);
        assert_eq!(poll["revision"], revision);
        assert!(poll["state"].is_null());
        assert_eq!(poll["stateRevision"], 1);
        assert_eq!(events.snapshot(), json!({"state":null,"stateRevision":1}));
        assert_eq!(poll["images"], json!([]));
        assert_eq!(poll["error"], "synchronization failed");
    }

    #[test]
    fn snapshots_pair_their_state_with_its_event_revision() {
        let mut events = Events::default();
        assert_eq!(events.snapshot(), json!({"state":null,"stateRevision":0}));
        assert_eq!(events.since(0)["stateRevision"], 0);
        events.accept(json!({"event":"state","state":{"preview":{"seconds":1}}}));
        let delayed = events.snapshot();
        let map_revision = events.map_revision;
        // Preview ticks need no command acknowledgement or commandRevision
        // change, but must make the previously captured response distinguishable.
        events.accept(json!({"event":"state","state":{"preview":{"seconds":5}}}));
        let current = events.snapshot();
        assert_eq!(delayed["stateRevision"], 1);
        assert_eq!(delayed["state"]["preview"]["seconds"], 1);
        assert_eq!(current["stateRevision"], 2);
        assert_eq!(current["state"]["preview"]["seconds"], 5);
        assert_eq!(events.since(0)["stateRevision"], current["stateRevision"]);
        assert_eq!(
            events.map_revision, map_revision,
            "playback does not rebuild the map"
        );
        for key in [
            "projectRoot",
            "projectGeneration",
            "selected",
            "mapRevision",
        ] {
            let mut state = events.snapshot()["state"].clone();
            state[key] = json!(1);
            events.accept(json!({"event":"state", "state":state}));
            assert_eq!(
                events.map_revision,
                events.state_revision(),
                "{key} refreshes the map"
            );
        }
    }

    #[test]
    fn invitation_revocation_cannot_split_state_version_and_session_capture() {
        for kind in [
            ResponseKind::Snapshot,
            ResponseKind::Poll(0),
            ResponseKind::Poll(1),
            ResponseKind::Session,
        ] {
            let events = sharing_events("/media/project", 7);
            let active = AtomicBool::new(true);
            let session = || json!({"sharing":active.load(Ordering::Acquire),"commandRevision":3});
            let delayed = capture_response(&events, kind, session);
            let mut transition_blocked = false;
            let during = capture_response(&events, kind, || {
                // Deterministically attempt the reader's generation/revocation
                // transition after the version is captured, before session is.
                match events.try_lock() {
                    Ok(mut events) => {
                        active.store(false, Ordering::Release);
                        events.accept(json!({"event":"state","state":{
                            "projectRoot":"/media/project","projectGeneration":8
                        }}));
                    }
                    Err(std::sync::TryLockError::WouldBlock) => transition_blocked = true,
                    Err(error) => panic!("unexpected lock failure: {error}"),
                }
                session()
            });
            let sharing = |value: &Value| {
                if matches!(kind, ResponseKind::Session) {
                    value["sharing"].clone()
                } else {
                    value["session"]["sharing"].clone()
                }
            };
            assert!(
                transition_blocked,
                "revocation must wait for the complete capture"
            );
            assert_eq!(during["stateRevision"], delayed["stateRevision"]);
            assert_eq!(sharing(&during), json!(true));
            // Once capture releases the lock, the reader can publish both the
            // revoked session and its new version. A delayed invite is older.
            {
                let mut events = events.lock().unwrap();
                active.store(false, Ordering::Release);
                events.accept(json!({"event":"state","state":{
                    "projectRoot":"/media/project","projectGeneration":8
                }}));
            }
            let revoked = capture_response(&events, kind, session);
            assert_eq!(sharing(&revoked), json!(false));
            assert!(revoked["stateRevision"].as_u64() > delayed["stateRevision"].as_u64());
        }
    }

    #[test]
    fn image_only_polls_keep_the_state_version_separate_from_the_cursor() {
        let mut events = Events::default();
        events.accept(json!({"event":"state","state":{"preview":{"seconds":1}}}));
        events.accept(json!({"event":"image","target":"preview","dataUrl":"frame"}));
        let image_only = events.since(1);
        assert_eq!(image_only["revision"], 2);
        assert_eq!(image_only["stateRevision"], 1);
        assert!(image_only["state"].is_null());
        assert_eq!(image_only["images"].as_array().unwrap().len(), 1);
        let caught_up = events.since(2);
        assert_eq!(caught_up["revision"], 2);
        assert_eq!(caught_up["stateRevision"], 1);
        assert!(caught_up["state"].is_null());
        assert!(caught_up["images"].as_array().unwrap().is_empty());
        assert_eq!(events.snapshot()["stateRevision"], 1);
        events.accept(json!({"event":"state","state":{"preview":{"seconds":5}}}));
        let next = events.since(2);
        assert_eq!(next["revision"], 3);
        assert_eq!(next["stateRevision"], 3);
        assert_eq!(next["state"]["preview"]["seconds"], 5);
        assert!(next["images"].as_array().unwrap().is_empty());
    }

    #[test]
    fn coalesces_frames_and_discards_old_project_images() {
        let mut events = Events::default();
        events.accept(json!({"event":"state","state":{"projectGeneration":1}}));
        for index in 0..1000 {
            events.accept(
                json!({"event":"image","target":"preview","index":index,"dataUrl":"frame"}),
            );
        }
        assert_eq!(events.since(0)["images"].as_array().unwrap().len(), 1);
        let revision = events.revision;
        assert!(
            events.since(revision)["images"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        events.accept(json!({"event":"state","state":{"projectGeneration":2}}));
        assert!(events.since(0)["images"].as_array().unwrap().is_empty());
    }

    #[test]
    fn same_project_reopen_and_rescan_invalidate_the_invitation_scope() {
        let mut events = Events::default();
        events.accept(json!({"event":"state","state":{
            "projectRoot":"/media/project", "projectGeneration":7, "scanning":false
        }}));
        // Both reopening this folder and starting a rescan increment generation,
        // even before any newly indexed sources are published.
        assert!(events.changes_project(&json!({"event":"state","state":{
            "projectRoot":"/media/project", "projectGeneration":8, "scanning":true
        }})));
        events.accept(json!({"event":"state","state":{
            "projectRoot":"/media/project", "projectGeneration":8, "scanning":true
        }}));
        assert!(events.changes_project(&json!({"event":"state","state":{
            "projectRoot":"/media/project", "projectGeneration":9, "scanning":false
        }})));
        assert!(events.changes_project(&json!({"event":"state","state":{
            "projectRoot":"/media/other", "projectGeneration":8
        }})));
    }

    #[test]
    fn metadata_selection_and_playback_keep_the_invitation_scope() {
        let mut events = Events::default();
        events.accept(json!({"event":"state","state":{
            "projectRoot":"/media/project", "projectGeneration":7
        }}));
        for changes in [
            json!({"selected":1}),
            json!({"items":[{"manualDate":"20261101", "displayName":"new label"}]}),
            json!({"preview":{"playing":true, "seconds":3.5}}),
        ] {
            let mut state = changes;
            state["projectRoot"] = json!("/media/project");
            state["projectGeneration"] = json!(7);
            assert!(!events.changes_project(&json!({"event":"state","state":state})));
        }
        assert!(!events.changes_project(&json!({
            "event":"image", "projectGeneration":8, "target":"preview"
        })));
    }
}
