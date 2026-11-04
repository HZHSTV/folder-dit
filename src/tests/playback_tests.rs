use super::*;
static NEXT_FIXTURE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn stop_synchronizes_with_the_paused_predicate_check() {
    let control = Arc::new(PlaybackControl::default());
    let mut paused = control.paused.lock().unwrap();
    *paused = true;
    let (entered_sender, entered_receiver) = mpsc::sync_channel(1);
    let (done_sender, done_receiver) = mpsc::sync_channel(1);
    let stopping = Arc::clone(&control);
    let stopper = thread::spawn(move || {
        entered_sender.send(()).unwrap();
        stopping.stop();
        done_sender.send(()).unwrap();
    });
    entered_receiver
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    // A waiter still owns the mutex after checking its predicate. Stop
    // must not publish/notify until wait atomically releases that mutex.
    let finished_while_locked = done_receiver.recv_timeout(Duration::from_millis(100));
    let stopped_while_locked = control.stop.load(Ordering::Relaxed);
    let (paused, _) = control
        .wake
        .wait_timeout_while(paused, Duration::from_secs(2), |_| {
            !control.stop.load(Ordering::Relaxed)
        })
        .unwrap();
    let stopped_after_wait = control.stop.load(Ordering::Relaxed);
    drop(paused);
    stopper.join().unwrap();
    assert!(matches!(
        finished_while_locked,
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    assert!(!stopped_while_locked);
    assert!(stopped_after_wait, "stop must wake the paused waiter");
}

#[test]
fn stop_cancels_both_paused_wait_paths() {
    let control = Arc::new(PlaybackControl::default());
    control.pause();
    let (sender, receiver) = mpsc::channel();
    let waiting = Arc::clone(&control);
    let first_sender = sender.clone();
    let first = thread::spawn(move || {
        first_sender.send(waiting.wait_until_playing()).unwrap();
    });
    let waiting = Arc::clone(&control);
    let second = thread::spawn(move || {
        let mut deadline = Instant::now() + Duration::from_secs(60);
        sender.send(waiting.wait_for_frame(&mut deadline)).unwrap();
    });
    control.stop();
    assert!(!receiver.recv_timeout(Duration::from_secs(2)).unwrap());
    assert!(!receiver.recv_timeout(Duration::from_secs(2)).unwrap());
    first.join().unwrap();
    second.join().unwrap();
}

#[test]
fn stop_recovers_a_poisoned_pause_mutex() {
    let control = Arc::new(PlaybackControl::default());
    let poisoning = Arc::clone(&control);
    assert!(
        thread::spawn(move || {
            let _paused = poisoning.paused.lock().unwrap();
            panic!("poison pause state for cancellation test");
        })
        .join()
        .is_err()
    );
    control.stop();
    assert!(control.stop.load(Ordering::Relaxed));
    assert!(!control.wait_until_playing());
    assert!(!control.wait_for_frame(&mut Instant::now()));
}

#[test]
fn stop_does_not_wait_for_decoder_or_encoder_slots() {
    let control = Arc::new(PlaybackControl::default());
    let decoder = control.process.lock().unwrap();
    let encoder = control.encoder.lock().unwrap();
    let (done_sender, done_receiver) = mpsc::sync_channel(1);
    let stopping = Arc::clone(&control);
    let stopper = thread::spawn(move || {
        stopping.stop();
        done_sender.send(()).unwrap();
    });
    let stopped_while_slots_locked = done_receiver.recv_timeout(Duration::from_secs(2));
    drop(decoder);
    drop(encoder);
    stopper.join().unwrap();
    assert!(stopped_while_slots_locked.is_ok());
    assert!(control.stop.load(Ordering::Relaxed));
}

const TEST_SIZE: ProxySize = ProxySize {
    width: 160,
    height: 90,
};

struct Fixture {
    directory: PathBuf,
    source: PathBuf,
    cache: Arc<ProxyCache>,
}

impl Fixture {
    fn new() -> Option<Self> {
        Self::with_source_filter("testsrc2=duration=9:size=160x90:rate=24")
    }

    fn with_source_filter(filter: &str) -> Option<Self> {
        let executable = env::var_os("FOLDER_FFMPEG").unwrap_or_else(|| "ffmpeg".into());
        let version = match std::process::Command::new(&executable)
            .arg("-version")
            .output()
        {
            Ok(output) => output,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("FFmpeg unavailable; skipping playback integration test");
                return None;
            }
            Err(error) => panic!("cannot check FFmpeg: {error}"),
        };
        assert!(version.status.success(), "FFmpeg -version failed");
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let sequence = NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed);
        let directory = env::temp_dir().join(format!(
            "folder-playback-{}-{unique}-{sequence}",
            std::process::id()
        ));
        std::fs::create_dir(&directory).unwrap();
        let fixture = Self {
            source: directory.join("source.mp4"),
            cache: Arc::new(ProxyCache::new(directory.join("cache"))),
            directory,
        };
        let output = std::process::Command::new(&executable)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-nostdin",
                "-f",
                "lavfi",
                "-i",
                filter,
                "-c:v",
                "mpeg4",
                "-q:v",
                "2",
                "-threads",
                "2",
            ])
            .arg(&fixture.source)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "fixture encoding failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Some(fixture)
    }

    fn playback(&self, seconds: f64) -> PlaybackRun {
        self.playback_at_speed(seconds, PlaybackSpeed::default())
    }

    fn playback_at_speed(&self, seconds: f64, playback_speed: PlaybackSpeed) -> PlaybackRun {
        self.playback_observed(seconds, playback_speed, || {})
    }

    fn playback_observed(
        &self,
        seconds: f64,
        playback_speed: PlaybackSpeed,
        published: impl Fn() + Send + 'static,
    ) -> PlaybackRun {
        let control = Arc::new(PlaybackControl::default());
        let (sender, receiver) = mpsc::sync_channel(64);
        let worker_control = Arc::clone(&control);
        let source = self.source.clone();
        let cache = Arc::clone(&self.cache);
        let worker = thread::spawn(move || {
            run_proxy_decoder(
                ProxyDecoderInput {
                    path: source,
                    offset_seconds: seconds,
                    has_audio: false,
                    playback_speed,
                    proxy_size: TEST_SIZE,
                    cache,
                },
                worker_control,
                sender,
                published,
            )
        });
        PlaybackRun {
            control,
            receiver,
            worker: Some(worker),
        }
    }

    fn paused_app(&self) -> FolderApp {
        let mut app = FolderApp::default();
        app.controller.model.preferences.autoplay = false;
        app.controller.proxy_cache = Some(Arc::clone(&self.cache));
        app.controller.model.preview_available_width = 640.0;
        app.controller.model.items.push(folder::MediaItem {
            relative_path: PathBuf::from("source.mp4"),
            absolute_path: self.source.clone(),
            media_type: folder::MediaType::Video,
            status: folder::MediaStatus::Ready,
            size: std::fs::metadata(&self.source).unwrap().len(),
            modified: None,
            metadata: None,
            probe_error: None,
        });
        app.controller.model.selected = Some(0);
        app
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

#[test]
fn video_thumbnail_pixels_match_reported_dimensions() {
    for filter in [
        "testsrc2=duration=0.1:size=160x90:rate=24",
        "testsrc2=duration=0.1:size=90x160:rate=24",
    ] {
        let Some(fixture) = Fixture::with_source_filter(filter) else {
            return;
        };
        let thumbnail = load_thumbnail(
            &fixture.source,
            folder::MediaType::Video,
            AccelerationMode::Software,
        )
        .unwrap();
        assert_eq!(thumbnail.size, folder::video_decode::THUMBNAIL_SIZE);
        assert_eq!(
            thumbnail.rgba.len(),
            thumbnail.size[0] * thumbnail.size[1] * 4
        );
        let (pixels, _) = thumbnail.rgba.as_chunks::<4>();
        assert!(pixels.iter().all(|pixel| pixel[3] == 255));
        assert!(pixels.iter().any(|pixel| pixel[0] > 0));
    }
}

struct PlaybackRun {
    control: Arc<PlaybackControl>,
    receiver: Receiver<PlaybackEvent>,
    worker: Option<thread::JoinHandle<()>>,
}

impl PlaybackRun {
    fn frame(&self) -> PlaybackFrame {
        loop {
            match self
                .receiver
                .recv_timeout(Duration::from_secs(10))
                .expect("playback did not produce a frame")
            {
                PlaybackEvent::Frame(frame) => {
                    assert_eq!(frame.size, TEST_SIZE);
                    assert_eq!(frame.rgba.len(), TEST_SIZE.width * TEST_SIZE.height * 4);
                    return frame;
                }
                PlaybackEvent::Error(error) => panic!("{error}"),
                PlaybackEvent::Warning(message) => eprintln!("playback warning: {message}"),
            }
        }
    }

    fn stop_and_check(&mut self) {
        self.control.stop();
        if let Some(worker) = self.worker.take() {
            worker.join().unwrap();
        }
        assert!(self.control.process.lock().unwrap().is_none());
        assert!(self.control.encoder.lock().unwrap().is_none());
        assert!(self.control.audio.lock().unwrap().is_none());
    }
}

impl Drop for PlaybackRun {
    fn drop(&mut self) {
        self.control.stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn wait_for_still(app: &mut FolderApp, context: &egui::Context) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.controller.preview_request.is_some() {
        app.controller.poll_workers(&repaint(context));
        assert!(Instant::now() < deadline, "still preview did not finish");
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        app.controller.model.preview_error.is_none(),
        "{:?}",
        app.controller.model.preview_error
    );
    assert!(app.controller.model.preview_image.is_some());
}

fn app_playback_frame(app: &FolderApp) -> PlaybackFrame {
    let playback = app
        .controller
        .playback
        .as_ref()
        .expect("playback did not start");
    loop {
        match playback.receiver.recv_timeout(Duration::from_secs(10)) {
            Ok(PlaybackEvent::Frame(frame)) => return frame,
            Ok(PlaybackEvent::Warning(message)) => eprintln!("{message}"),
            Ok(PlaybackEvent::Error(error)) => panic!("{error}"),
            Err(error) => panic!("playback did not produce a frame: {error}"),
        }
    }
}

#[test]
fn hardware_decode_playback_preserves_seek_and_cleans_up() {
    use folder::preferences::{AccelerationMode, VideoPreferences};
    let Some(mut fixture) = Fixture::new() else {
        return;
    };
    fixture.cache = Arc::new(ProxyCache::with_video_preferences(
        fixture.directory.join("hardware-cache"),
        VideoPreferences {
            decode: AccelerationMode::Hardware,
            encode: AccelerationMode::Software,
        },
    ));
    let source_before = std::fs::read(&fixture.source).unwrap();
    let mut playback = fixture.playback(2.5);
    let first = playback.frame();
    let second = playback.frame();
    assert!((first.seconds - 2.5).abs() < 1e-8);
    assert!((second.seconds - first.seconds - 1.0 / PROXY_FPS).abs() < 1e-8);
    assert_ne!(first.rgba, second.rgba);
    playback.stop_and_check();
    assert_eq!(std::fs::read(&fixture.source).unwrap(), source_before);
}

#[test]
fn foreground_selection_prepares_current_chunk_immediately_and_resizing_refreshes_it() {
    let Some(mut fixture) = Fixture::new() else {
        return;
    };
    // Test foreground scheduling, resolution changes, and cache reuse without
    // including the separate hardware admission and fallback timeout budgets.
    fixture.cache = Arc::new(ProxyCache::with_video_preferences(
        fixture.directory.join("cache"),
        folder::preferences::VideoPreferences {
            decode: AccelerationMode::Software,
            encode: AccelerationMode::Software,
        },
    ));
    let context = egui::Context::default();
    let mut app = fixture.paused_app();
    // A previous selection's seek debounce must not delay this selection.
    app.controller.preview_change_at = Some(Instant::now());
    app.controller.update_preview(&repaint(&context));
    assert_eq!(
        app.controller.preview_request,
        Some((fixture.source.clone(), 0))
    );
    assert!(!app.controller.model.is_playing && app.controller.playback.is_none());
    assert!(
        app.controller.pending_probes.is_empty(),
        "metadata still has its own debounce"
    );
    wait_for_still(&mut app, &context);
    assert_eq!(
        app.controller.model.preview_image.as_ref().unwrap().size,
        [640, 360]
    );
    let directories = std::fs::read_dir(fixture.directory.join("cache"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    assert_eq!(directories.len(), 1);
    let chunks = std::fs::read_dir(&directories[0])
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "ts"))
        .collect::<Vec<_>>();
    assert_eq!(
        chunks.len(),
        1,
        "the foreground still request only prepares its current chunk"
    );
    assert_eq!(
        chunks[0].file_name().unwrap(),
        "chunk-00000000000000000000.ts"
    );
    let modified = std::fs::metadata(&chunks[0]).unwrap().modified().unwrap();

    // A loaded still at the same timestamp must refresh when its size changes,
    // without starting playback for a paused selection.
    app.controller.model.preview_available_width = 800.0;
    app.controller.update_preview(&repaint(&context));
    assert!(app.controller.preview_request.is_some());
    assert!(!app.controller.model.is_playing && app.controller.playback.is_none());
    wait_for_still(&mut app, &context);
    assert_eq!(
        app.controller.model.preview_image.as_ref().unwrap().size,
        [854, 480]
    );

    // Returning to the original size reuses the already completed chunk.
    app.controller.model.preview_available_width = 640.0;
    app.controller.update_preview(&repaint(&context));
    wait_for_still(&mut app, &context);
    assert_eq!(
        std::fs::metadata(&chunks[0]).unwrap().modified().unwrap(),
        modified
    );
}

fn wait_for_selected_buffer(app: &mut FolderApp, context: &egui::Context) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        app.controller.poll_workers(&repaint(context));
        app.controller.update_selected_proxy(&repaint(context));
        match app.controller.selected_proxy.as_ref().unwrap().status() {
            IdleProxyStatus::Complete => break,
            IdleProxyStatus::Error { message, .. } => panic!("{message}"),
            _ => {}
        }
        assert!(
            Instant::now() < deadline,
            "selected video did not finish buffering"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn paused_selection_buffers_to_end_even_with_project_idle_render_disabled() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    let context = egui::Context::default();
    let mut app = fixture.paused_app();
    app.controller.model.preferences.proxy.idle_render = false;
    app.controller.update_preview(&repaint(&context));
    app.controller.update_selected_proxy(&repaint(&context));
    assert!(app.controller.selected_proxy.is_some());
    assert_eq!(
        app.controller.selected_proxy.as_ref().unwrap().status(),
        IdleProxyStatus::Waiting
    );
    wait_for_still(&mut app, &context);
    wait_for_selected_buffer(&mut app, &context);
    assert!(!app.controller.model.is_playing && app.controller.playback.is_none());
    assert_eq!(
        fixture
            .cache
            .completed_ranges(&fixture.source, ProxySize::for_preview_width(640.0))
            .unwrap(),
        vec![(0.0, 9.0)],
    );
    // Advancing the playhead must not restart the completed fill or change
    // the original starting chunk. Explicit seeks use stop_playback below.
    app.controller.model.preview_seconds = 5.0;
    app.controller.update_selected_proxy(&repaint(&context));
    assert_eq!(
        app.controller
            .selected_proxy_scope
            .as_ref()
            .unwrap()
            .start_chunk,
        0
    );
    assert_eq!(
        app.controller.selected_proxy.as_ref().unwrap().status(),
        IdleProxyStatus::Complete
    );
    app.controller.stop_playback();
    assert!(app.controller.selected_proxy.is_none());
}

#[test]
fn explicit_seek_restarts_selected_buffer_from_new_chunk_and_drops_stale_preparation() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    let context = egui::Context::default();
    let mut app = fixture.paused_app();
    app.controller.update_preview(&repaint(&context));
    app.controller.update_selected_proxy(&repaint(&context));
    let old_preview = Arc::clone(app.controller.preview_control.as_ref().unwrap());
    let old_generation = app.controller.preview_generation;
    app.controller.model.preview_seconds = 6.1;
    app.controller.stop_playback();
    assert!(old_preview.stop.load(Ordering::Relaxed));
    assert!(app.controller.selected_proxy.is_none());
    assert_ne!(app.controller.preview_generation, old_generation);
    app.controller.update_preview(&repaint(&context));
    app.controller.update_selected_proxy(&repaint(&context));
    assert_eq!(
        app.controller
            .selected_proxy_scope
            .as_ref()
            .unwrap()
            .start_chunk,
        3
    );
    wait_for_still(&mut app, &context);
    wait_for_selected_buffer(&mut app, &context);
    assert!(!app.controller.model.is_playing);
    let ranges = fixture
        .cache
        .completed_ranges(&fixture.source, ProxySize::for_preview_width(640.0))
        .unwrap();
    assert!(
        ranges.contains(&(6.0, 9.0)),
        "missing forward buffer: {ranges:?}"
    );
    assert!(
        ranges
            .iter()
            .all(|(start, end)| *end <= 2.0 || *start >= 6.0),
        "seek unexpectedly filled the skipped middle: {ranges:?}"
    );
}

#[test]
fn play_preserves_matching_preparation_and_stop_still_cancels_both_workers() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    let context = egui::Context::default();
    let mut app = fixture.paused_app();
    app.controller.update_preview(&repaint(&context));
    let preparation = Arc::clone(app.controller.preview_control.as_ref().unwrap());
    let generation = app.controller.preview_generation;
    let item = app.controller.model.items[0].clone();
    app.controller.toggle_playback(&item, &repaint(&context));
    assert!(Arc::ptr_eq(
        app.controller.preview_control.as_ref().unwrap(),
        &preparation
    ));
    assert!(!preparation.stop.load(Ordering::Relaxed));
    assert_eq!(app.controller.preview_generation, generation);
    assert_eq!(
        app.controller.preview_request,
        Some((fixture.source.clone(), 0))
    );
    let frame = app_playback_frame(&app);
    assert_eq!(frame.seconds, 0.0);
    assert_eq!(frame.size, ProxySize::for_preview_width(640.0));
    let playback = Arc::clone(&app.controller.playback.as_ref().unwrap().control);
    app.controller.stop_playback();
    assert!(preparation.stop.load(Ordering::Relaxed));
    assert!(playback.stop.load(Ordering::Relaxed));
    assert_ne!(app.controller.preview_generation, generation);
    app.controller.poll_workers(&repaint(&context));
    assert!(
        app.controller.model.preview_image.is_none(),
        "stale preparation result was accepted"
    );
}

#[test]
fn seek_selection_and_resolution_changes_cancel_obsolete_preparation() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    let context = egui::Context::default();
    let mut app = fixture.paused_app();
    app.controller.update_preview(&repaint(&context));
    let initial = Arc::clone(app.controller.preview_control.as_ref().unwrap());
    app.controller.model.preview_seconds = 2.1;
    app.controller.update_preview(&repaint(&context));
    assert!(initial.stop.load(Ordering::Relaxed));
    assert_eq!(
        app.controller.preview_request,
        Some((fixture.source.clone(), 2100))
    );

    let seek = Arc::clone(app.controller.preview_control.as_ref().unwrap());
    app.controller.model.preview_available_width = 800.0;
    app.controller.update_preview(&repaint(&context));
    assert!(seek.stop.load(Ordering::Relaxed));
    assert_eq!(
        app.controller.model.preview_proxy_size,
        Some(ProxySize::for_preview_width(800.0))
    );
    assert!(!app.controller.model.is_playing);

    let resized = Arc::clone(app.controller.preview_control.as_ref().unwrap());
    let second_path = fixture.directory.join("second.mp4");
    std::fs::copy(&fixture.source, &second_path).unwrap();
    let mut second = app.controller.model.items[0].clone();
    second.absolute_path = second_path.clone();
    second.relative_path = PathBuf::from("second.mp4");
    app.controller.model.items.push(second);
    app.controller.model.selected = Some(1);
    app.controller.update_preview(&repaint(&context));
    assert!(resized.stop.load(Ordering::Relaxed));
    assert_eq!(app.controller.preview_request, Some((second_path, 0)));
    wait_for_still(&mut app, &context);
    assert_eq!(app.controller.model.preview_seconds, 0.0);
    assert!(!app.controller.model.is_playing);
}

#[test]
fn play_rejects_wrong_size_preparation_and_resize_preserves_play_intent() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    let context = egui::Context::default();
    let mut app = fixture.paused_app();
    app.controller.update_preview(&repaint(&context));
    let preparation = Arc::clone(app.controller.preview_control.as_ref().unwrap());
    app.controller.model.preview_available_width = 800.0;
    let item = app.controller.model.items[0].clone();
    app.controller.toggle_playback(&item, &repaint(&context));
    assert!(preparation.stop.load(Ordering::Relaxed));
    assert_eq!(
        app_playback_frame(&app).size,
        ProxySize::for_preview_width(800.0)
    );

    let playback = Arc::clone(&app.controller.playback.as_ref().unwrap().control);
    app.controller.model.preview_seconds = 0.5;
    app.controller.model.preview_available_width = 640.0;
    app.controller.update_preview(&repaint(&context));
    assert!(playback.stop.load(Ordering::Relaxed));
    assert!(app.controller.model.is_playing);
    let frame = app_playback_frame(&app);
    assert_eq!(frame.size, ProxySize::for_preview_width(640.0));
    assert_eq!(frame.seconds, 0.5);
    app.controller.stop_playback();
}

#[test]
fn paused_playback_resize_replaces_visible_frame_when_still_is_ready() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    let context = egui::Context::default();
    let mut app = fixture.paused_app();
    app.controller.update_preview(&repaint(&context));
    let item = app.controller.model.items[0].clone();
    app.controller.toggle_playback(&item, &repaint(&context));
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.controller.model.playback_image.is_none() {
        app.controller.poll_playback(&repaint(&context));
        assert!(
            Instant::now() < deadline,
            "playback texture was not displayed"
        );
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        app.controller.model.playback_image.as_ref().unwrap().size,
        [640, 360]
    );
    app.controller.toggle_playback(&item, &repaint(&context));
    assert!(!app.controller.model.is_playing);

    app.controller.model.preview_available_width = 800.0;
    app.controller.update_preview(&repaint(&context));
    assert!(
        app.controller.model.playback_image.is_some(),
        "retain the old frame while loading"
    );
    wait_for_still(&mut app, &context);
    assert!(!app.controller.model.is_playing && app.controller.playback.is_none());
    assert!(app.controller.model.playback_image.is_none());
    let visible = app.controller.model.playback_image.as_ref().or(app
        .controller
        .model
        .preview_image
        .as_ref());
    assert_eq!(visible.unwrap().size, [854, 480]);
}

#[test]
fn playback_crosses_proxy_chunk_boundary_in_source_time() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    let mut playback = fixture.playback(1.9);
    for index in 46..52 {
        let frame = playback.frame();
        assert!(
            (frame.seconds - index as f64 / 24.0).abs() < 1e-8,
            "unexpected source time {} for frame {index}",
            frame.seconds
        );
    }
    playback.stop_and_check();
}

#[test]
fn nonaligned_seek_uses_the_next_proxy_frame() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    let mut playback = fixture.playback(5.14);
    assert!((playback.frame().seconds - 124.0 / 24.0).abs() < 1e-8);
    assert!((playback.frame().seconds - 125.0 / 24.0).abs() < 1e-8);
    playback.stop_and_check();
}

#[test]
fn pause_resume_keeps_decoder_and_paces_frames() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    let (published, timestamps) = mpsc::channel();
    let mut playback = fixture.playback_observed(0.5, PlaybackSpeed::default(), move || {
        let _ = published.send(Instant::now());
    });
    let first = playback.frame();
    let process_id = playback
        .control
        .process
        .lock()
        .unwrap()
        .as_ref()
        .map(std::process::Child::id);
    playback.control.pause();
    thread::sleep(Duration::from_millis(50));
    while let Ok(event) = playback.receiver.try_recv() {
        if let PlaybackEvent::Error(error) = event {
            panic!("{error}");
        }
    }
    assert!(matches!(
        playback.receiver.recv_timeout(Duration::from_millis(150)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    let deadline = Instant::now() + Duration::from_secs(5);
    while playback.control.process.lock().unwrap().is_some() {
        assert!(
            Instant::now() < deadline,
            "paused playback retained a completed decoder"
        );
        assert!(matches!(
            playback.receiver.recv_timeout(Duration::from_millis(20)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
    }
    // Observe delivery on the producer: a busy test consumer may receive several
    // correctly paced frames from its queue at once after being descheduled.
    while timestamps.try_recv().is_ok() {}
    playback.control.resume();
    let resumed = playback.frame();
    assert!(resumed.seconds > first.seconds);
    let start = timestamps.recv_timeout(Duration::from_secs(5)).unwrap();
    // Deliberately delay the consumer to cover the hosted-runner scheduling case.
    thread::sleep(Duration::from_millis(200));
    let mut last_published = start;
    for offset in 1..=3 {
        let next = playback.frame();
        last_published = timestamps.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!((next.seconds - resumed.seconds - offset as f64 / 24.0).abs() < 1e-8);
    }
    assert!(
        last_published.duration_since(start) >= Duration::from_millis(80),
        "frames burst after resume instead of following the playback clock"
    );
    let resumed_process = playback
        .control
        .process
        .lock()
        .unwrap()
        .as_ref()
        .map(std::process::Child::id);
    // A bounded chunk can finish decoding into its temporary frame file while
    // playback is paused. Reuse those frames; a still-running child stays the same.
    assert!(resumed_process.is_none() || resumed_process == process_id);
    playback.stop_and_check();
}

#[test]
fn playback_finishes_at_last_partial_chunk() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    let mut playback = fixture.playback(7.9);
    let mut times = Vec::new();
    loop {
        match playback.receiver.recv_timeout(Duration::from_secs(10)) {
            Ok(PlaybackEvent::Frame(frame)) => times.push(frame.seconds),
            Ok(PlaybackEvent::Warning(message)) => eprintln!("playback warning: {message}"),
            Ok(PlaybackEvent::Error(error)) => panic!("{error}"),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("playback did not finish at EOF"),
        }
    }
    assert_eq!(times.len(), 26);
    for (offset, seconds) in times.iter().enumerate() {
        assert!((*seconds - (190 + offset) as f64 / 24.0).abs() < 1e-8);
    }
    assert!(times.last().copied().unwrap() < 9.0);
    playback.stop_and_check();
}

#[test]
fn still_preview_reuses_chunk_and_cleans_decoder() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    // This checks cache reuse, not equality between native and software decoders.
    // Hardware contention can select a different decoder for the second read,
    // and their RGBA conversion need not be bit-identical for the same frame.
    let cache = ProxyCache::with_video_preferences(
        fixture.directory.join("cache"),
        folder::preferences::VideoPreferences {
            decode: AccelerationMode::Software,
            ..fixture.cache.video_preferences()
        },
    );
    let control = PlaybackControl::default();
    let first = extract_video_frame(&fixture.source, 5.14, &control, &cache, TEST_SIZE).unwrap();
    assert_eq!(cache.revision(), 1, "the first read publishes one chunk");
    let second = extract_video_frame(&fixture.source, 5.14, &control, &cache, TEST_SIZE).unwrap();
    assert_eq!(cache.revision(), 1, "the second read reuses that chunk");
    assert_eq!(first.0.size, [160, 90]);
    assert_eq!(first.0.rgba, second.0.rgba);
    assert!((first.1.unwrap() - 124.0 / PROXY_FPS).abs() < 1e-8);
    assert_eq!(first.1, second.1);
    assert!(control.process.lock().unwrap().is_none());
    assert!(control.encoder.lock().unwrap().is_none());
}

#[test]
fn eof_still_uses_actual_proxy_timestamp_for_marking_and_backward_step() {
    let Some(fixture) = Fixture::with_source_filter("testsrc2=duration=8.96:size=160x90:rate=25")
    else {
        return;
    };
    let control = PlaybackControl::default();
    let preview = load_preview_image(
        &fixture.source,
        folder::MediaType::Video,
        8.96,
        &control,
        Some(&fixture.cache),
        TEST_SIZE,
    )
    .unwrap();
    // 224 source frames at 25fps produce 215 proxy frames, not ceil(8.96*24).
    let actual_seconds = 214.0 / PROXY_FPS;
    assert!((preview.1.unwrap() - actual_seconds).abs() < 1e-8);

    let context = egui::Context::default();
    let mut app = FolderApp::default();
    app.controller.model.items.push(folder::MediaItem {
        relative_path: PathBuf::from("source.mp4"),
        absolute_path: fixture.source.clone(),
        media_type: folder::MediaType::Video,
        status: folder::MediaStatus::Ready,
        size: std::fs::metadata(&fixture.source).unwrap().len(),
        modified: None,
        metadata: Some(folder::MediaMetadata {
            duration_seconds: Some(8.96),
            frame_rate: None,
            width: Some(160),
            height: Some(90),
            video_codec: Some("mpeg4".into()),
            audio_codec: None,
            has_audio: false,
            capture_time: None,
        }),
        probe_error: None,
    });
    app.controller.model.selected = Some(0);
    app.controller.model.preview_path = Some(fixture.source.clone());
    app.controller.proxy_cache = Some(Arc::clone(&fixture.cache));
    app.controller.model.preview_seconds = 8.96;
    app.controller.preview_generation = 4;
    app.controller.preview_request = Some((fixture.source.clone(), 8960));
    app.controller
        .worker_sender
        .send(WorkerResult::Preview(
            3,
            fixture.source.clone(),
            8960,
            Ok(preview.clone()),
        ))
        .unwrap();
    app.controller.poll_workers(&repaint(&context));
    assert_eq!(app.controller.model.preview_seconds, 8.96);
    assert!(app.controller.model.preview_image.is_none());
    app.controller
        .worker_sender
        .send(WorkerResult::Preview(
            4,
            fixture.source.clone(),
            8960,
            Ok(preview.clone()),
        ))
        .unwrap();
    app.controller.poll_workers(&repaint(&context));
    assert!((app.controller.model.preview_seconds - actual_seconds).abs() < 1e-8);
    assert_eq!(
        app.controller.model.loaded_preview_seconds,
        Some((actual_seconds * 1000.0) as u64 as f64 / 1000.0)
    );
    app.controller.mark_video_range(true);
    assert_eq!(app.controller.model.split_in, Some(actual_seconds));
    app.controller.update_preview(&repaint(&context));
    assert!(
        app.controller.preview_request.is_none(),
        "the snapped still must not reload"
    );

    let previous =
        stepped_preview_seconds(app.controller.model.preview_seconds, 8.96, false).unwrap();
    assert!((previous - 213.0 / PROXY_FPS).abs() < 1e-8);
    let previous_preview = extract_video_frame(
        &fixture.source,
        previous,
        &control,
        &fixture.cache,
        TEST_SIZE,
    )
    .unwrap();
    assert!((previous_preview.1.unwrap() - previous).abs() < 1e-8);
    assert_ne!(preview.0.rgba, previous_preview.0.rgba);
    assert!(control.process.lock().unwrap().is_none());
    assert!(control.encoder.lock().unwrap().is_none());
}

#[test]
fn seek_frame_rounds_up_and_rejects_invalid_positions() {
    assert_eq!(seek_frame(0.0).unwrap(), (0, 0));
    assert_eq!(seek_frame(1.9).unwrap(), (0, 46));
    assert_eq!(seek_frame(1.99).unwrap(), (1, 0));
    assert_eq!(seek_frame(2.0).unwrap(), (1, 0));
    assert_eq!(seek_frame(3.9).unwrap(), (1, 46));
    assert_eq!(seek_frame(3.99).unwrap(), (2, 0));
    assert_eq!(seek_frame(4.0).unwrap(), (2, 0));
    assert_eq!(seek_frame(5.14).unwrap(), (2, 28));
    assert_eq!(seek_frame(124.0 / 24.0).unwrap(), (2, 28));
    for invalid in [
        -0.1,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        u32::MAX as f64 + 1.0,
    ] {
        assert!(seek_frame(invalid).is_err());
    }
}

#[test]
fn proxy_size_tracks_preview_width_thresholds() {
    assert_eq!(
        ProxySize::for_preview_width(699.0),
        ProxySize {
            width: 640,
            height: 360
        }
    );
    assert_eq!(
        ProxySize::for_preview_width(700.0),
        ProxySize {
            width: 854,
            height: 480
        }
    );
    assert_eq!(
        ProxySize::for_preview_width(1099.0),
        ProxySize {
            width: 854,
            height: 480
        }
    );
    assert_eq!(
        ProxySize::for_preview_width(1100.0),
        ProxySize {
            width: 1280,
            height: 720
        }
    );
}

#[test]
fn playback_speed_changes_wall_clock_pacing_without_changing_source_timestamps() {
    let Some(fixture) = Fixture::with_source_filter("testsrc2=duration=1:size=160x90:rate=24")
    else {
        return;
    };
    fixture
        .cache
        .ensure_chunk(
            &fixture.source,
            0,
            TEST_SIZE,
            &std::sync::atomic::AtomicBool::new(false),
            &std::sync::Mutex::new(None),
        )
        .unwrap()
        .unwrap();
    for rate in [0.5, 2.0] {
        let (published, timestamps) = mpsc::channel();
        let mut run =
            fixture.playback_observed(0.0, PlaybackSpeed::try_from(rate).unwrap(), move || {
                let _ = published.send(Instant::now());
            });
        let first = run.frame();
        assert_eq!(first.seconds, 0.0);
        let started = timestamps.recv_timeout(Duration::from_secs(5)).unwrap();
        if rate == 2.0 {
            // The bounded queue can hold the whole clip. A delayed consumer
            // must not turn correctly paced playback into a speed-test failure.
            thread::sleep(Duration::from_millis(2100));
        }
        let mut last = first;
        let mut last_published = started;
        for _ in 1..24 {
            last = run.frame();
            last_published = timestamps.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        assert!((last.seconds - 23.0 / 24.0).abs() < 1e-6);
        // Decoder/OS delays can extend delivery, but never justify early frames.
        // The exact speed-scaled schedule (including fast rates) is checked
        // separately without imposing a host-performance ceiling.
        let expected = 23.0 / (24.0 * rate);
        assert!(last_published.duration_since(started).as_secs_f64() >= expected * 0.85);
        run.stop_and_check();
    }
}
