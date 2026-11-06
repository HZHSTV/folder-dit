use super::*;
use std::sync::atomic::AtomicU64;

static SEQUENCE: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "folder-source-tape-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).unwrap();
        Self(root)
    }
    fn controller(&self) -> Controller {
        let mut controller = Controller::default();
        controller.model.project_root = Some(self.0.clone());
        controller.model.preferences.playback_mode = PlaybackMode::SourceTape;
        controller.model.preferences.file_view = FileView::List;
        controller.model.preferences.autoplay = false;
        // These state-transition fixtures deliberately never launch real media tools.
        controller.model.media_tools_error = Some("state-transition fixture".into());
        controller.model.items = vec![
            media(&self.0, "first.mp4", folder::MediaType::Video, Some(2.0)),
            media(&self.0, "second.mp4", folder::MediaType::Video, Some(3.0)),
            media(&self.0, "still.jpg", folder::MediaType::Image, None),
        ];
        controller.model.selected = Some(0);
        controller.model.preview_path = Some(self.0.join("first.mp4"));
        controller
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn media(
    root: &std::path::Path,
    path: &str,
    media_type: folder::MediaType,
    duration: Option<f64>,
) -> folder::MediaItem {
    folder::MediaItem {
        relative_path: PathBuf::from(path),
        absolute_path: root.join(path),
        media_type,
        status: folder::MediaStatus::Ready,
        size: 10,
        modified: None,
        probe_error: None,
        metadata: duration.map(|duration| folder::MediaMetadata {
            duration_seconds: Some(duration),
            frame_rate: None,
            width: Some(4),
            height: Some(4),
            video_codec: Some("h264".into()),
            audio_codec: None,
            has_audio: false,
            capture_time: None,
        }),
    }
}

fn finish_playback(controller: &mut Controller, completed: bool, error: bool, playing: bool) {
    let control = Arc::new(PlaybackControl::default());
    control.completed.store(completed, Ordering::Release);
    let (sender, receiver) = mpsc::sync_channel(2);
    if error {
        sender
            .send(PlaybackEvent::Error("decoder failed".into()))
            .unwrap();
    }
    drop(sender);
    controller.playback = Some(PlaybackState { control, receiver });
    controller.model.is_playing = playing;
    controller.poll_playback(&Repaint::default());
}

#[test]
fn source_tape_uses_filtered_render_order_original_indices_and_valid_durations() {
    let fixture = Fixture::new();
    let mut controller = fixture.controller();
    controller.model.items = vec![
        media(&fixture.0, "z.mp4", folder::MediaType::Video, Some(3.0)),
        media(&fixture.0, "a/one.mp4", folder::MediaType::Video, Some(2.0)),
        media(&fixture.0, "image.jpg", folder::MediaType::Image, None),
        media(&fixture.0, "missing.mp4", folder::MediaType::Video, None),
        media(
            &fixture.0,
            "nan.mp4",
            folder::MediaType::Video,
            Some(f64::NAN),
        ),
        media(&fixture.0, "zero.mp4", folder::MediaType::Video, Some(0.0)),
        media(
            &fixture.0,
            "infinite.mp4",
            folder::MediaType::Video,
            Some(f64::INFINITY),
        ),
        media(
            &fixture.0,
            "overflow.mp4",
            folder::MediaType::Video,
            Some(u32::MAX as f64 + 1.0),
        ),
    ];
    controller.model.preview_path = Some(fixture.0.join("z.mp4"));
    controller.model.preview_seconds = 1.0;
    let list = controller.model.source_tape();
    assert_eq!(
        list.segments
            .iter()
            .map(|segment| segment.index)
            .collect::<Vec<_>>(),
        [0, 1]
    );
    assert_eq!(list.duration, 5.0);
    assert_eq!(list.excluded_count, 6);
    assert_eq!(list.seconds, Some(1.0));
    controller.model.preferences.file_view = FileView::Tree;
    let tree = controller.model.source_tape();
    assert_eq!(
        tree.segments
            .iter()
            .map(|segment| segment.index)
            .collect::<Vec<_>>(),
        [1, 0]
    );
    assert_eq!(tree.seconds, Some(3.0));
    assert_ne!(list.revision, tree.revision);
    controller.model.query = "z.mp4".into();
    let filtered = controller.model.source_tape();
    assert_eq!(filtered.segments.len(), 1);
    assert_eq!(filtered.segments[0].index, 0);
    assert_eq!(filtered.excluded_count, 0);
    assert_ne!(filtered.revision, tree.revision);
    controller.model.items[0].absolute_path = fixture.0.join("replacement.mp4");
    assert_ne!(filtered.revision, controller.model.source_tape().revision);
    assert_eq!(controller.model.source_tape().seconds, None);
}

#[test]
fn source_tape_boundary_mapping_and_frame_steps_cross_sources_without_skipping_indices() {
    let fixture = Fixture::new();
    let controller = fixture.controller();
    let tape = controller.model.source_tape();
    assert_eq!(tape.locate(0.0), Some((0, 0.0)));
    assert_eq!(tape.locate(2.0), Some((1, 0.0)));
    assert_eq!(tape.locate(2.5), Some((1, 0.5)));
    assert_eq!(tape.locate(5.0), Some((1, 71.0 / 24.0)));
    for invalid in [-1.0, 5.01, f64::NAN, f64::INFINITY] {
        assert_eq!(tape.locate(invalid), None);
    }
    assert_eq!(tape.step(0, 47.0 / 24.0, true), Some((1, 0.0)));
    assert_eq!(tape.step(1, 0.0, false), Some((0, 47.0 / 24.0)));
    assert_eq!(tape.step(0, 0.0, false), Some((0, 0.0)));
    assert_eq!(tape.step(1, 3.0, true), Some((1, 71.0 / 24.0)));
    assert_eq!(tape.step(2, 0.0, true), None);
}

#[test]
fn source_tape_seek_is_atomic_preserves_play_intent_and_rejects_stale_tape() {
    let fixture = Fixture::new();
    for autoplay in [false, true] {
        for playing in [false, true] {
            let mut controller = fixture.controller();
            controller.model.preferences.autoplay = autoplay;
            controller.model.is_playing = playing;
            controller.model.split_in = Some(0.5);
            controller.model.split_out = Some(1.5);
            controller.model.split_source = Some(fixture.0.join("first.mp4"));
            let revision = controller.model.source_tape().revision;
            controller
                .seek_source_tape(2.5, &revision, &Repaint::default())
                .unwrap();
            assert_eq!(controller.model.selected, Some(1));
            assert_eq!(controller.model.preview_seconds, 0.5);
            assert_eq!(controller.model.autoplay_pending, playing);
            assert_eq!(controller.model.split_in, None);
            assert_eq!(controller.model.split_out, None);
            controller.model.items[0]
                .metadata
                .as_mut()
                .unwrap()
                .duration_seconds = Some(4.0);
            assert!(
                controller
                    .seek_source_tape(1.0, &revision, &Repaint::default())
                    .is_err()
            );
            assert_eq!(controller.model.selected, Some(1));
            assert_eq!(controller.model.preview_seconds, 0.5);
        }
    }
}

#[test]
fn source_tape_only_advances_on_natural_playing_eof_and_stops_after_final_source() {
    let fixture = Fixture::new();
    for (completed, error, playing) in [
        (false, false, true),
        (false, true, true),
        (true, false, false),
        (true, true, true),
    ] {
        let mut controller = fixture.controller();
        finish_playback(&mut controller, completed, error, playing);
        assert_eq!(controller.model.selected, Some(0));
        assert!(!controller.model.autoplay_pending);
    }
    let mut controller = fixture.controller();
    finish_playback(&mut controller, true, false, true);
    assert_eq!(controller.model.selected, Some(1));
    assert_eq!(controller.model.preview_seconds, 0.0);
    assert!(controller.model.autoplay_pending);
    controller.model.autoplay_pending = false;
    finish_playback(&mut controller, true, false, true);
    assert_eq!(controller.model.selected, Some(1));
    assert_eq!(controller.model.preview_seconds, 3.0);
    assert_eq!(controller.model.source_tape().seconds, Some(5.0));
    assert!(!controller.model.is_playing);
    assert!(!controller.model.autoplay_pending);
    controller.toggle_selected_playback(&Repaint::default());
    assert_eq!(controller.model.selected, Some(0));
    assert_eq!(controller.model.preview_seconds, 0.0);
    assert!(controller.model.autoplay_pending);
    let mut filtered = fixture.controller();
    filtered.model.query = "second".into();
    finish_playback(&mut filtered, true, false, true);
    assert_eq!(filtered.model.selected, Some(0));
    assert!(!filtered.model.autoplay_pending);
}

#[test]
fn source_tape_mode_preserves_selection_and_playback_and_can_start_from_excluded_selection() {
    let fixture = Fixture::new();
    let mut controller = fixture.controller();
    controller.model.preferences.playback_mode = PlaybackMode::Clip;
    controller.model.preview_seconds = 1.25;
    controller.model.is_playing = true;
    controller
        .set_playback_mode(PlaybackMode::SourceTape)
        .unwrap();
    assert_eq!(
        ProjectConfig::load(&fixture.0).unwrap().playback_mode,
        PlaybackMode::SourceTape
    );
    assert_eq!(controller.model.selected, Some(0));
    assert_eq!(controller.model.preview_seconds, 1.25);
    assert!(controller.model.is_playing);
    controller.model.is_playing = false;
    controller.model.selected = Some(2);
    controller.model.preview_path = Some(fixture.0.join("still.jpg"));
    assert_eq!(controller.model.source_tape().seconds, None);
    controller.toggle_selected_playback(&Repaint::default());
    assert_eq!(controller.model.selected, Some(0));
    assert!(controller.model.autoplay_pending);
}

#[test]
fn source_tape_controller_steps_across_boundary_while_clip_mode_stays_on_source() {
    let fixture = Fixture::new();
    let mut controller = fixture.controller();
    controller.model.preview_seconds = 47.0 / 24.0;
    controller.step_video_frame(true, &Repaint::default());
    assert_eq!(controller.model.selected, Some(1));
    assert_eq!(controller.model.preview_seconds, 0.0);
    assert!(!controller.model.autoplay_pending);
    controller.step_video_frame(false, &Repaint::default());
    assert_eq!(controller.model.selected, Some(0));
    assert_eq!(controller.model.preview_seconds, 47.0 / 24.0);
    controller.model.preferences.playback_mode = PlaybackMode::Clip;
    controller.step_video_frame(true, &Repaint::default());
    assert_eq!(controller.model.selected, Some(0));
    assert_eq!(controller.model.preview_seconds, 47.0 / 24.0);
}

#[test]
fn native_clip_view_keeps_source_tape_preference_without_cross_source_playback() {
    let fixture = Fixture::new();
    let mut browser = fixture.controller();
    browser.model.preferences.save(&fixture.0).unwrap();
    let mut native = FolderApp::default().controller;
    native.model = std::mem::take(&mut browser.model);
    native.model.preferences = ProjectConfig::load(&fixture.0).unwrap();

    // The legacy timeline is source-local, even for a project saved in Tape mode.
    native.model.preview_seconds = 47.0 / 24.0;
    native.step_video_frame(true, &Repaint::default());
    assert_eq!(native.model.selected, Some(0));
    assert_eq!(native.model.preview_seconds, 47.0 / 24.0);
    finish_playback(&mut native, true, false, true);
    assert_eq!(native.model.selected, Some(0));
    assert!(!native.model.autoplay_pending);
    assert!(!native.model.is_playing);

    // Play must not implicitly select the beginning of the saved tape.
    native.model.selected = Some(2);
    native.model.preview_path = Some(fixture.0.join("still.jpg"));
    native.toggle_selected_playback(&Repaint::default());
    assert_eq!(native.model.selected, Some(2));
    assert!(!native.model.autoplay_pending);
    let revision = native.model.source_tape().revision;
    assert!(
        native
            .seek_source_tape(0.0, &revision, &Repaint::default())
            .is_err()
    );
    assert_eq!(native.model.selected, Some(2));

    // Editing another preference in the native view must retain the browser mode.
    native.set_autoplay(true);
    assert_eq!(
        native.model.preferences.playback_mode,
        PlaybackMode::SourceTape
    );
    assert_eq!(
        ProjectConfig::load(&fixture.0).unwrap().playback_mode,
        PlaybackMode::SourceTape
    );
}

#[test]
fn source_tape_resume_does_not_reactivate_a_completed_worker() {
    let fixture = Fixture::new();
    let mut controller = fixture.controller();
    controller.model.preview_seconds = 1.5;
    let control = Arc::new(PlaybackControl::default());
    // Natural EOF has been published but cleanup still retains the sender.
    control.completed.store(true, Ordering::Release);
    control.stop();
    let (sender, receiver) = mpsc::sync_channel(2);
    controller.playback = Some(PlaybackState { control, receiver });
    controller.model.is_playing = true;
    controller.toggle_selected_playback(&Repaint::default());
    assert!(!controller.model.is_playing);
    controller.poll_playback(&Repaint::default());
    assert!(
        controller.playback.is_some(),
        "cleanup has not disconnected yet"
    );

    // Play must restart from the paused visible source time, not revive a
    // stopped worker and consume its old EOF as a new playback completion.
    // This fixture disables media tools, so that restart must remain paused.
    controller.toggle_selected_playback(&Repaint::default());
    drop(sender);
    controller.poll_playback(&Repaint::default());
    assert_eq!(
        controller.model.selected,
        Some(0),
        "stale EOF advanced the tape after resume"
    );
    assert_eq!(controller.model.preview_seconds, 1.5);
    assert!(!controller.model.is_playing);
    assert!(!controller.model.autoplay_pending);
}

#[test]
fn source_tape_resume_reuses_a_live_paused_worker() {
    let fixture = Fixture::new();
    let mut controller = fixture.controller();
    controller.model.preview_seconds = 1.5;
    let control = Arc::new(PlaybackControl::default());
    control.pause();
    let (_sender, receiver) = mpsc::sync_channel(2);
    controller.playback = Some(PlaybackState {
        control: Arc::clone(&control),
        receiver,
    });
    controller.toggle_selected_playback(&Repaint::default());
    assert!(controller.model.is_playing);
    assert!(Arc::ptr_eq(
        &controller.playback.as_ref().unwrap().control,
        &control
    ));
    assert!(!*control.paused.lock().unwrap());
    assert!(!control.stop.load(Ordering::Relaxed));
    assert_eq!(controller.model.selected, Some(0));
    assert_eq!(controller.model.preview_seconds, 1.5);
}
