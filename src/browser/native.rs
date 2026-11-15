//! A native view adapter to the same guarded session used by browser clients.
use super::{
    NativeAction,
    bridge::{Bridge, ResponseKind},
    host::Host,
    http,
};
use base64::Engine;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex, atomic::Ordering, mpsc},
    thread::JoinHandle,
    time::Duration,
};

pub(crate) struct NativeImage {
    pub generation: u64,
    pub index: usize,
    pub preview: bool,
    pub pixels: Option<image::RgbaImage>,
}

#[derive(Default)]
pub(crate) struct Update {
    pub snapshot: Option<Value>,
    pub images: VecDeque<NativeImage>,
    pub error: Option<String>,
    pub completed: Vec<Value>,
}

enum Request {
    Command(Value),
    Scrub {
        gesture: u64,
        value: Value,
    },
    Dialog {
        name: String,
        use_project: bool,
        context: Value,
        language: folder::appearance::Language,
    },
    Sharing {
        address: Option<String>,
        generation: u64,
    },
}

pub(crate) struct NativeHost {
    host: Option<Host>,
    queue: mpsc::SyncSender<Request>,
    latest: Arc<Mutex<Update>>,
    worker: Option<JoinHandle<()>>,
}

/// A workspace page borrows the owner's session, never its lifetime or DB.
#[derive(Clone)]
pub(crate) struct NativeClient {
    bridge: Arc<Bridge>,
}

impl NativeClient {
    pub fn snapshot(&self) -> Value {
        // Pair the command revision with the state published by that command.
        let _serial = self.bridge.command_gate.lock().unwrap();
        self.bridge.response(ResponseKind::Snapshot, false)
    }

    pub fn stopped(&self) -> bool {
        self.bridge.stopping.load(Ordering::Relaxed)
    }

    /// Called only by the map page's background controller worker.
    pub fn command(&self, command: Value, context: &Value) -> Result<(), String> {
        let _serial = self
            .bridge
            .command_gate
            .lock()
            .map_err(|_| "Session lock failed")?;
        http::execute_command(&self.bridge, &command_context(command, context), None)
    }
}

pub(crate) struct NativeDialog {
    bridge: Arc<Bridge>,
    action: NativeAction,
    root: Option<String>,
}

impl NativeDialog {
    /// Run IPC preparation on a background executor before opening the picker.
    pub fn prepare(mut self) -> (Self, Result<(), String>) {
        self.root = super::native_action_root(&self.bridge);
        let result = super::prepare_native_action(&self.bridge, &self.action);
        (self, result)
    }

    /// Run on the UI thread, outside a GPUI update: the modal loop can re-enter
    /// the app through native window messages. The caller supplies the owner.
    pub fn pick(&self, picker: rfd::FileDialog) -> Result<super::NativePath, String> {
        super::pick_native_path(&self.action, self.root.as_deref(), picker)
    }

    /// Keep the guard until the backend has acknowledged and published the result.
    pub fn finish(self, selected: Result<super::NativePath, String>) {
        let result =
            super::finish_native_action(&self.bridge, &self.action, self.root.as_deref(), selected);
        let _ = self.action.reply.send(result);
        self.bridge.touch();
    }
}

impl NativeHost {
    pub fn client(&self) -> Option<NativeClient> {
        self.host.as_ref().map(|host| NativeClient {
            bridge: Arc::clone(&host.bridge),
        })
    }
    pub fn start(project: Option<PathBuf>) -> Result<Self, String> {
        let host = Host::start(project, true)?;
        println!("Folder DIT: {}", host.url());
        let bridge = Arc::clone(&host.bridge);
        let actions = host.sender.clone();
        let (queue, receiver) = mpsc::sync_channel(32);
        let latest = Arc::new(Mutex::new(Update::default()));
        let updates = Arc::clone(&latest);
        let worker = std::thread::spawn(move || {
            let mut cursor = 0;
            let mut cached_state = Value::Null;
            let mut pending_images = VecDeque::new();
            let mut scrub_chain: Option<(u64, Option<Value>)> = None;
            while !bridge.stopping.load(Ordering::Relaxed) {
                let mut completed = None;
                let result = match receiver.recv_timeout(Duration::from_millis(40)) {
                    Ok(Request::Command(value)) => {
                        let _serial = bridge.command_gate.lock().unwrap();
                        let result = http::execute_command(&bridge, &value, None);
                        // A picker may replace the project before an already
                        // queued view refresh reaches the backend. Such rejected
                        // refreshes are obsolete, not failed user edits.
                        let result = if result.is_err()
                            && stale_view_request(&value, bridge.state().as_ref())
                        {
                            Ok(())
                        } else {
                            result
                        };
                        if result.is_ok()
                            && matches!(
                                value["command"]["type"].as_str(),
                                Some(
                                    "filters"
                                        | "save_rule"
                                        | "manual_date"
                                        | "merge_duplicate_rules"
                                )
                            )
                        {
                            completed = Some(value["command"].clone());
                        }
                        result
                    }
                    Ok(Request::Scrub { gesture, value }) => {
                        let _serial = bridge.command_gate.lock().unwrap();
                        // Continue from the exact response to our preceding seek,
                        // never a newer poll that may contain a collaborator's edit.
                        let predecessor = scrub_chain.as_ref().filter(|(id, _)| *id == gesture);
                        if predecessor.is_some_and(|(_, response)| response.is_none()) {
                            Ok(()) // A rejected gesture stays cancelled until a new drag.
                        } else {
                            let value = predecessor
                                .and_then(|(_, response)| response.as_ref())
                                .map(|response| command_context(value["command"].clone(), response))
                                .unwrap_or(value);
                            let result = http::execute_command(&bridge, &value, None);
                            scrub_chain = Some((
                                gesture,
                                result
                                    .as_ref()
                                    .ok()
                                    .map(|_| bridge.response(ResponseKind::Snapshot, false)),
                            ));
                            result
                        }
                    }
                    Ok(Request::Dialog {
                        name,
                        use_project,
                        context,
                        language,
                    }) => {
                        let import_preset = name == "importPreset";
                        dispatch_dialog(&bridge, &actions, name, use_project, context, language)
                            .map(|applied| {
                                if applied && import_preset {
                                    completed = Some(json!({"type":"import_preset"}));
                                }
                            })
                    }
                    Ok(Request::Sharing {
                        address,
                        generation,
                    }) => {
                        let _serial = bridge.command_gate.lock().unwrap();
                        let result = if let Some(address) = address {
                            if bridge.dialog_open.load(Ordering::Acquire) {
                                Err("请先完成本地文件选择".into())
                            } else if bridge
                                .state()
                                .is_none_or(|state| state["projectGeneration"] != generation)
                            {
                                Err("项目已改变，请重试此操作".into())
                            } else {
                                bridge.start_sharing(&address, actions.clone())
                            }
                        } else {
                            bridge.sharing.lock().unwrap().take();
                            Ok(())
                        };
                        if result.is_ok() {
                            bridge.command_revision.fetch_add(1, Ordering::AcqRel);
                        }
                        result
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => Ok(()),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };
                let mut batch = {
                    let _serial = bridge.command_gate.lock().unwrap();
                    bridge.response(ResponseKind::Poll(cursor), false)
                };
                retain_poll_state(&mut batch, &mut cached_state);
                cursor = batch["revision"].as_u64().unwrap_or(cursor);
                let images = batch["images"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(decode_image)
                    .collect::<Vec<_>>();
                for frame in images {
                    pending_images.retain(|old: &NativeImage| {
                        !(old.preview == frame.preview
                            && (frame.preview
                                || (old.generation == frame.generation
                                    && old.index == frame.index)))
                    });
                    pending_images.push_back(frame);
                }
                while pending_images.len() > 128 {
                    pending_images.pop_front();
                }
                let mut update = updates.lock().unwrap();
                if let Some(command) = completed {
                    if update.completed.len() == 64 {
                        update.completed.remove(0);
                    }
                    update.completed.push(command);
                }
                if let Err(error) = result {
                    update.error = Some(error);
                }
                if let Some(error) = batch["error"].as_str() {
                    update.error = Some(error.into());
                }
                // Image events may precede their matching periodic state event.
                // Hold them until the UI can associate their generation/selection.
                let generation = batch["state"]["projectGeneration"].as_u64().unwrap_or(0);
                let selected = batch["state"]["selected"].as_u64();
                let mut waiting = VecDeque::new();
                for frame in pending_images.drain(..) {
                    if frame.generation < generation {
                        continue;
                    }
                    if frame.generation > generation
                        || (frame.preview && selected != Some(frame.index as u64))
                    {
                        waiting.push_back(frame);
                        continue;
                    }
                    update.images.retain(|old| {
                        !(old.preview == frame.preview
                            && (frame.preview || old.index == frame.index))
                    });
                    update.images.push_back(frame);
                }
                pending_images = waiting;
                while update.images.len() > 128 {
                    update.images.pop_front();
                }
                update.snapshot = Some(batch);
            }
        });
        Ok(Self {
            host: Some(host),
            queue,
            latest,
            worker: Some(worker),
        })
    }

    pub fn take_update(&self) -> Update {
        std::mem::take(&mut *self.latest.lock().unwrap())
    }

    pub fn stopped(&self) -> bool {
        self.host
            .as_ref()
            .is_none_or(|host| host.bridge.stopping.load(Ordering::Relaxed))
    }

    pub fn next_dialog(&self) -> Option<NativeDialog> {
        let host = self.host.as_ref()?;
        Some(NativeDialog {
            bridge: Arc::clone(&host.bridge),
            action: host.actions.as_ref()?.try_recv().ok()?,
            root: None,
        })
    }

    pub fn command(&self, command: Value, snapshot: &Value) -> Result<(), String> {
        self.send(Request::Command(command_context(command, snapshot)))
    }

    pub fn scrub(&self, gesture: u64, command: Value, snapshot: &Value) -> Result<(), String> {
        self.send(Request::Scrub {
            gesture,
            value: command_context(command, snapshot),
        })
    }

    pub fn dialog(
        &self,
        name: &str,
        use_project: bool,
        snapshot: &Value,
        language: folder::appearance::Language,
    ) -> Result<(), String> {
        self.send(Request::Dialog {
            name: name.into(),
            use_project,
            context: command_context(Value::Null, snapshot),
            language,
        })
    }

    pub fn sharing(&self, address: Option<String>, snapshot: &Value) -> Result<(), String> {
        self.send(Request::Sharing {
            address,
            generation: snapshot["state"]["projectGeneration"].as_u64().unwrap_or(0),
        })
    }

    pub fn open_browser(&self) -> Result<(), String> {
        super::open_browser(&self.host.as_ref().ok_or("应用已关闭")?.url())
    }

    fn send(&self, request: Request) -> Result<(), String> {
        self.queue
            .try_send(request)
            .map_err(|_| "操作队列已满或应用已关闭，请稍后重试".into())
    }
}

impl Drop for NativeHost {
    fn drop(&mut self) {
        self.host.take(); // Stop/reap the backend before waiting for its adapter.
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

// Browser polls omit unchanged state. A native update can outlive multiple polls,
// so publish a complete state alongside its image batch and session revision.
fn retain_poll_state(batch: &mut Value, cached: &mut Value) {
    if batch["state"].is_object() {
        *cached = batch["state"].clone();
    } else if batch["error"].is_null() {
        batch["state"] = cached.clone();
    } else {
        *cached = Value::Null;
    }
}

fn command_context(command: Value, snapshot: &Value) -> Value {
    json!({"command": command,
        "projectGeneration": snapshot["state"]["projectGeneration"],
        "expectedSelection": snapshot["state"]["selected"],
        "commandRevision": snapshot["session"]["commandRevision"]})
}

fn stale_view_request(request: &Value, state: Option<&Value>) -> bool {
    matches!(
        request["command"]["type"].as_str(),
        Some("thumbnails" | "preview_width" | "dialog")
    ) && state.is_some_and(|state| {
        state["projectGeneration"].as_u64().is_some()
            && request["projectGeneration"] != state["projectGeneration"]
    })
}

fn dispatch_dialog(
    bridge: &Bridge,
    actions: &mpsc::SyncSender<NativeAction>,
    name: String,
    use_project: bool,
    context: Value,
    language: folder::appearance::Language,
) -> Result<bool, String> {
    let (reply, response) = mpsc::sync_channel(1);
    {
        let _serial = bridge.command_gate.lock().unwrap();
        let global = matches!(name.as_str(), "chooseProject" | "chooseMediaTools");
        if !global
            && bridge
                .state()
                .is_none_or(|state| state["projectGeneration"] != context["projectGeneration"])
        {
            return Err("项目已改变，请重试此操作".into());
        }
        if bridge.sharing.lock().unwrap().is_some()
            && context["commandRevision"].as_u64()
                != Some(bridge.command_revision.load(Ordering::Acquire))
        {
            return Err("协作工作区已更新，请等待界面刷新后重试".into());
        }
        let selection = if name == "exportRange" {
            Some(json!({"index": context["expectedSelection"]}))
        } else {
            None
        };
        if name == "exportRange"
            && bridge
                .state()
                .is_none_or(|state| state["selected"] != context["expectedSelection"])
        {
            return Err("所选素材已改变，请重新设置导出范围".into());
        }
        if bridge.dialog_open.swap(true, Ordering::AcqRel) {
            return Err("已有文件选择窗口打开".into());
        }
        if actions
            .try_send(NativeAction {
                name,
                use_project,
                language,
                generation: if global {
                    None
                } else {
                    context["projectGeneration"].as_u64()
                },
                selection,
                reply,
            })
            .is_err()
        {
            bridge.dialog_open.store(false, Ordering::Release);
            return Err("无法打开本地文件选择窗口".into());
        }
    }
    let result = loop {
        match response.recv_timeout(Duration::from_millis(100)) {
            Ok(result) => break result,
            Err(mpsc::RecvTimeoutError::Timeout) if !bridge.stopping.load(Ordering::Relaxed) => {}
            Err(_) => break Err("应用已关闭".into()),
        }
    };
    bridge.dialog_open.store(false, Ordering::Release);
    result
}

fn decode_image(value: &Value) -> Option<NativeImage> {
    let pixels = if let Some(data) = value["dataUrl"].as_str() {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data.strip_prefix("data:image/jpeg;base64,")?)
            .ok()?;
        let mut pixels = image::load_from_memory(&bytes).ok()?.to_rgba8();
        // GPUI RenderImage consumes BGRA pixels, not RGBA.
        for pixel in pixels.pixels_mut() {
            pixel.0.swap(0, 2);
        }
        Some(pixels)
    } else {
        None
    };
    Some(NativeImage {
        generation: value["projectGeneration"].as_u64()?,
        index: value["index"].as_u64()? as usize,
        preview: value["target"] == "preview",
        pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_obsolete_view_refreshes_are_silent_after_project_changes() {
        let state = json!({"projectGeneration":8});
        for kind in [
            "thumbnails",
            "preview_width",
            "dialog",
            "filters",
            "manual_date",
            "save_rule",
        ] {
            let request = json!({"command":{"type":kind}, "projectGeneration":7});
            assert_eq!(
                stale_view_request(&request, Some(&state)),
                matches!(kind, "thumbnails" | "preview_width" | "dialog")
            );
            assert!(!stale_view_request(
                &request,
                Some(&json!({"projectGeneration":7}))
            ));
            assert!(!stale_view_request(&request, None));
        }
    }
    #[test]
    fn incremental_polls_preserve_state_for_images_and_session_updates() {
        let mut cached = Value::Null;
        let state = json!({"projectGeneration":2,"selected":4,"items":[{"index":4}]});
        let mut first = json!({"state":state,"stateRevision":7});
        retain_poll_state(&mut first, &mut cached);
        let mut image_only = json!({"state":null,"stateRevision":7,"images":[{"index":4}],"session":{"commandRevision":8}});
        retain_poll_state(&mut image_only, &mut cached);
        assert_eq!(image_only["state"], state);
        let mut next = json!({"state":{"projectGeneration":3,"selected":null},"stateRevision":9});
        retain_poll_state(&mut next, &mut cached);
        assert_eq!(cached["projectGeneration"], 3);
        let mut failed = json!({"state":null,"error":"backend stopped"});
        retain_poll_state(&mut failed, &mut cached);
        assert!(failed["state"].is_null() && cached.is_null());
    }
    #[test]
    fn captured_commands_keep_the_displayed_selection_and_revisions() {
        let snapshot =
            json!({"state":{"projectGeneration":3,"selected":8},"session":{"commandRevision":21}});
        let request = command_context(json!({"type":"generate_label"}), &snapshot);
        assert_eq!(request["projectGeneration"], 3);
        assert_eq!(request["expectedSelection"], 8);
        assert_eq!(request["commandRevision"], 21);
    }
    #[test]
    fn image_clear_keeps_generation_and_original_media_index() {
        let frame = decode_image(
            &json!({"projectGeneration":5,"index":9,"target":"preview","dataUrl":null}),
        )
        .unwrap();
        assert_eq!((frame.generation, frame.index, frame.preview), (5, 9, true));
        assert!(frame.pixels.is_none());
        assert!(decode_image(&json!({"dataUrl":"https://example.com/image.jpg"})).is_none());
    }
}
