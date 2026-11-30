//! UI-independent local sidecar. The controller remains the sole owner of
//! domain transitions, persistence, playback, and background worker lifetimes.
mod actions;
mod protocol;
mod state;
#[cfg(test)]
mod tests;
mod transport;

use crate::controller::Controller;
use crate::presentation::Repaint;
use protocol::{Command, parse_request};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::thread;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(16);
const STATE_INTERVAL: Duration = Duration::from_millis(100);
const IMAGE_INTERVAL: Duration = Duration::from_millis(40);

#[derive(Default)]
struct Session {
    controller: Controller,
    dialog_open: bool,
    thumbnail_queue: VecDeque<usize>,
    thumbnail_generation: u64,
    preview_identity: Option<(u64, usize)>,
    preview_visible: bool,
    generation: u64,
    image_paths: Vec<std::path::PathBuf>,
    was_scanning: bool,
}
impl Session {
    fn tick(&mut self, repaint: &Repaint) {
        self.controller.poll_workers(repaint);
        self.refresh_identity();
        self.controller.poll_playback(repaint);
        self.controller.update_preview(repaint);
        self.submit_thumbnail_requests(repaint);
        self.controller.update_selected_proxy(repaint);
        self.controller.update_idle_proxy(repaint);
        self.controller.update_buffered_ranges(repaint);
    }

    fn submit_thumbnail_requests(&mut self, repaint: &Repaint) {
        if !self.controller.model.scanning && !self.controller.organization_running() {
            while let Some(&index) = self.thumbnail_queue.front() {
                if let Some(item) = self.controller.model.items.get(index)
                    && !self.controller.request_thumbnail(
                        item.absolute_path.clone(),
                        item.media_type,
                        repaint,
                    )
                {
                    break;
                }
                self.thumbnail_queue.pop_front();
            }
        }
    }
}

pub(crate) fn run() -> Result<(), String> {
    let (incoming, receiver) = mpsc::sync_channel(32);
    // These I/O threads are deliberately detached: OS pipe reads/writes may
    // block indefinitely after the host dies. They never own the controller.
    thread::spawn(move || transport::read_input(std::io::stdin().lock(), incoming));
    let (writer, output) = mpsc::sync_channel(16);
    let output_closed = Arc::new(AtomicBool::new(false));
    let closed = Arc::clone(&output_closed);
    let output_thread = thread::spawn(move || {
        let result = transport::write_output(std::io::stdout().lock(), output);
        closed.store(true, Ordering::Release);
        result
    });
    let result = run_session(
        receiver,
        &writer,
        &output_closed,
        folder::appearance::default_path(),
    );
    drop(writer);
    let deadline = Instant::now() + Duration::from_millis(500);
    while !output_thread.is_finished() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    if output_thread.is_finished() {
        let output_result = output_thread
            .join()
            .map_err(|_| "IPC writer failed".to_string())?;
        output_result.map_err(|error| format!("IPC output failed: {error}"))?;
    }
    result
}

fn run_session(
    receiver: Receiver<transport::Input>,
    writer: &SyncSender<Vec<u8>>,
    output_closed: &AtomicBool,
    appearance_path: Result<std::path::PathBuf, String>,
) -> Result<(), String> {
    let mut session = Session::default();
    session.controller.load_appearance(appearance_path);
    let repaint = Repaint::new(|_| {});
    session
        .controller
        .check_media_tools(None, false, &repaint)?;
    let mut last_state =
        serde_json::to_vec(&serde_json::json!({"event": "state", "state": session.snapshot()}))
            .map_err(|error| error.to_string())?;
    enqueue_required(writer, last_state.clone())?;
    let mut published_selection = (session.generation, session.controller.model.selected);
    let mut state_at = Instant::now() - STATE_INTERVAL;
    let mut image_at = Instant::now() - IMAGE_INTERVAL;
    loop {
        if output_closed.load(Ordering::Acquire) {
            return Err("IPC host disconnected".into());
        }
        let mut snapshot = false;
        let wait = TICK
            .min(STATE_INTERVAL.saturating_sub(state_at.elapsed()))
            .min(IMAGE_INTERVAL.saturating_sub(image_at.elapsed()));
        match receiver.recv_timeout(wait) {
            Ok(transport::Input::Line(line)) => match parse_request(&line) {
                Ok(request) => {
                    let shutdown = matches!(request.command, Command::Shutdown);
                    snapshot = matches!(request.command, Command::Snapshot);
                    let result = session.execute_guarded(
                        request.command,
                        request.expected_generation,
                        request.expected_selection,
                        &repaint,
                    );
                    let reply = match result {
                        Ok(Some(indices)) => {
                            serde_json::json!({"id": request.id, "ok": true, "indices": indices})
                        }
                        Ok(None) => serde_json::json!({"id": request.id, "ok": true}),
                        Err(error) => {
                            serde_json::json!({"id": request.id, "ok": false, "error": error})
                        }
                    };
                    enqueue_required(writer, serde_json::to_vec(&reply).unwrap())?;
                    if shutdown && reply["ok"] == true {
                        break;
                    }
                }
                Err((id, error)) => enqueue_required(
                    writer,
                    serde_json::to_vec(&serde_json::json!({"id": id, "ok": false, "error": error}))
                        .unwrap(),
                )?,
            },
            Ok(transport::Input::Failure(error)) => return Err(error),
            Ok(transport::Input::Eof) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        session.tick(&repaint);
        // A state precedes images of a newly selected source, so consumers can
        // reject late image events by project generation and original index.
        if snapshot
            || state_at.elapsed() >= STATE_INTERVAL
            || session.current_preview_identity() != session.preview_identity
        {
            let state = serde_json::to_vec(
                &serde_json::json!({"event": "state", "state": session.snapshot()}),
            )
            .map_err(|error| error.to_string())?;
            if (snapshot || state != last_state) && enqueue_optional(writer, state.clone())? {
                last_state = state;
                published_selection = (session.generation, session.controller.model.selected);
            }
            state_at = Instant::now();
        }
        if image_at.elapsed() >= IMAGE_INTERVAL {
            if published_selection == (session.generation, session.controller.model.selected) {
                session.send_images(writer)?;
            }
            image_at = Instant::now();
        }
    }
    // Session drops here, stopping proxy/preview/playback/export before waiting
    // for stdout; writer backpressure can never hold those resources alive.
    Ok(())
}

fn enqueue_required(writer: &SyncSender<Vec<u8>>, value: Vec<u8>) -> Result<(), String> {
    writer.try_send(value).map_err(|error| match error {
        TrySendError::Full(_) => "IPC host is not consuming replies".into(),
        TrySendError::Disconnected(_) => "IPC host disconnected".into(),
    })
}
fn enqueue_optional(writer: &SyncSender<Vec<u8>>, value: Vec<u8>) -> Result<bool, String> {
    match writer.try_send(value) {
        Ok(()) => Ok(true),
        Err(TrySendError::Full(_)) => Ok(false),
        Err(TrySendError::Disconnected(_)) => Err("IPC host disconnected".into()),
    }
}
