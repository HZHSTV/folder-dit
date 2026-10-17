use super::*;
use std::fs;
use std::time::SystemTime;

struct ProjectFixture(PathBuf);

impl ProjectFixture {
    fn new() -> Self {
        let root = env::temp_dir().join(format!(
            "folder-app-project-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn media(&self, name: &str) -> folder::MediaItem {
        let absolute_path = self.0.join(name);
        let metadata = fs::metadata(&absolute_path).unwrap();
        folder::MediaItem {
            relative_path: PathBuf::from(name),
            absolute_path,
            media_type: folder::MediaType::Unknown,
            status: folder::MediaStatus::Ready,
            size: metadata.len(),
            modified: metadata.modified().ok(),
            metadata: None,
            probe_error: None,
        }
    }
}

impl Drop for ProjectFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn completed_scan_relocates_labels_and_persists_same_media_id() {
    let fixture = ProjectFixture::new();
    fs::write(fixture.0.join("old.mov"), b"unique original content").unwrap();
    let (database, mut tags) =
        folder::project_storage::open_project_database(&fixture.0, None, None).unwrap();
    let inventory = scan_media_identities(&[fixture.media("old.mov")]);
    reconcile_media_identities(&mut tags, &inventory);
    tags.display_labels
        .insert(PathBuf::from("old.mov"), "My clip".into());
    tags.save_sqlite_refresh(&database).unwrap();
    let id = tags.media_records[&PathBuf::from("old.mov")].id;
    fs::rename(fixture.0.join("old.mov"), fixture.0.join("new.mov")).unwrap();
    let item = fixture.media("new.mov");
    let identities = scan_media_identities(std::slice::from_ref(&item));
    let mut app = FolderApp::default();
    app.project_root = Some(fixture.0.clone());
    app.tag_path = Some(database.clone());
    app.tags = tags;
    app.scan_generation = 7;
    app.scanning = true;
    app.worker_sender
        .send(WorkerResult::Scan(
            7,
            fixture.0.clone(),
            Ok((
                folder::ScanReport {
                    items: vec![item],
                    warnings: vec![],
                },
                identities,
            )),
        ))
        .unwrap();
    app.poll_workers(&egui::Context::default());
    let saved = TagStore::load_sqlite_readonly(&database).unwrap();
    assert_eq!(
        saved.display_label(std::path::Path::new("new.mov")),
        Some("My clip")
    );
    assert_eq!(saved.media_records[&PathBuf::from("new.mov")].id, id);
    assert!(!saved.media_records.contains_key(&PathBuf::from("old.mov")));
    assert_eq!(app.items.len(), 1);
    assert!(!app.scanning);
    assert!(app.message.contains("已识别 1 个移动文件"));
}

#[test]
fn older_scan_cannot_replace_current_project_inventory() {
    let fixture = ProjectFixture::new();
    let mut app = FolderApp::default();
    app.project_root = Some(fixture.0.clone());
    app.scan_generation = 2;
    app.scanning = true;
    app.worker_sender
        .send(WorkerResult::Scan(
            1,
            fixture.0.clone(),
            Ok((folder::ScanReport::default(), vec![])),
        ))
        .unwrap();
    app.poll_workers(&egui::Context::default());
    assert!(app.scanning);
    assert!(app.tag_path.is_none());
}

fn video_app() -> FolderApp {
    let mut app = FolderApp::default();
    let absolute_path = PathBuf::from("/tmp/range-fixture.mov");
    app.items.push(folder::MediaItem {
        relative_path: PathBuf::from("range-fixture.mov"),
        absolute_path: absolute_path.clone(),
        media_type: folder::MediaType::Video,
        status: folder::MediaStatus::Ready,
        size: 123,
        modified: None,
        metadata: Some(folder::MediaMetadata {
            duration_seconds: Some(20.0),
            width: Some(640),
            height: Some(360),
            video_codec: Some("h264".into()),
            audio_codec: None,
            has_audio: false,
            capture_time: None,
        }),
        probe_error: None,
    });
    app.selected = Some(0);
    app.preview_path = Some(absolute_path);
    app.show_proxy_location = false;
    app
}

#[test]
fn range_markers_swap_reversed_points_and_reject_equal_or_incomplete_range() {
    let mut app = video_app();
    app.preview_seconds = 4.25;
    app.mark_video_range(true);
    assert_eq!(app.selected_video_range(), None);
    app.preview_seconds = 2.0;
    app.mark_video_range(false);
    assert_eq!(app.selected_video_range(), Some((2.0, 4.25)));
    assert!(app.message.contains("已自动交换"));
    app.preview_seconds = 6.0;
    app.mark_video_range(true);
    assert_eq!(app.selected_video_range(), Some((4.25, 6.0)));
    app.preview_seconds = 4.25;
    app.mark_video_range(false);
    assert_eq!(
        app.selected_video_range(),
        None,
        "equal points cannot export"
    );
    app.preview_seconds = 11.5;
    app.mark_video_range(false);
    assert_eq!(app.selected_video_range(), Some((4.25, 11.5)));
    let mut other = app.items[0].clone();
    other.absolute_path = PathBuf::from("/tmp/other-video.mov");
    app.items.push(other);
    app.selected = Some(1);
    assert_eq!(
        app.selected_video_range(),
        None,
        "a different video must not inherit the previous range"
    );
    app.selected = Some(0);
    app.items[0].media_type = folder::MediaType::Image;
    assert_eq!(app.selected_video_range(), None);
}

#[test]
fn io_shortcuts_mark_video_but_respect_text_entry() {
    let mut app = video_app();
    let context = egui::Context::default();
    for (key, seconds, typing) in [
        (egui::Key::I, 3.0, false),
        (egui::Key::O, 9.0, true),
        (egui::Key::O, 12.0, false),
    ] {
        app.preview_seconds = seconds;
        app.text_input_focused = typing;
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let _ = context.run(input, |ctx| app.handle_keyboard(ctx));
        if typing {
            assert!(app.split_out.is_none());
        }
        let _ = context.run(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |_| {},
        );
    }
    assert_eq!(app.selected_video_range(), Some((3.0, 12.0)));
}

fn space_input(repeat: bool, modifiers: egui::Modifiers) -> egui::RawInput {
    egui::RawInput {
        events: vec![egui::Event::Key {
            key: egui::Key::Space,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers,
        }],
        ..Default::default()
    }
}

#[test]
fn space_pauses_and_resumes_once_with_timeline_focus() {
    let mut app = video_app();
    let control = Arc::new(PlaybackControl::default());
    let (_sender, receiver) = mpsc::sync_channel(2);
    app.playback = Some(PlaybackState {
        control: control.clone(),
        receiver,
    });
    app.is_playing = true;
    app.preview_seconds = 5.25;
    let context = egui::Context::default();
    let timeline_id = egui::Id::new("test-timeline");
    app.timeline_slider_id = Some(timeline_id);
    let _ = context.run(space_input(false, egui::Modifiers::NONE), |ctx| {
        ctx.memory_mut(|memory| memory.request_focus(timeline_id));
        app.handle_keyboard(ctx);
        assert!(!ctx.input(|input| input.key_pressed(egui::Key::Space)));
    });
    assert!(!app.is_playing);
    assert!(*control.paused.lock().unwrap());
    let _ = context.run(space_input(true, egui::Modifiers::NONE), |ctx| {
        app.handle_keyboard(ctx);
        assert!(!ctx.input(|input| input.key_pressed(egui::Key::Space)));
    });
    assert!(!app.is_playing, "holding Space must not resume playback");
    let mut release = space_input(false, egui::Modifiers::NONE);
    if let egui::Event::Key { pressed, .. } = &mut release.events[0] {
        *pressed = false;
    }
    let _ = context.run(release, |_| {});
    let _ = context.run(space_input(false, egui::Modifiers::NONE), |ctx| {
        app.handle_keyboard(ctx);
    });
    assert!(app.is_playing);
    assert!(!*control.paused.lock().unwrap());
    assert_eq!(
        app.preview_seconds, 5.25,
        "resume must preserve the playhead"
    );
}

#[test]
fn space_respects_text_dialogs_modifiers_and_video_selection() {
    for case in 0..11 {
        let mut app = video_app();
        app.is_playing = true;
        let mut modifiers = egui::Modifiers::NONE;
        match case {
            0 => app.text_input_focused = true,
            1 => app.show_rules = true,
            2 => app.show_proxy_location = true,
            3 => app.show_organize_plan = true,
            4 => app.items[0].media_type = folder::MediaType::Image,
            5 => app.selected = None,
            6 => modifiers.shift = true,
            7 => modifiers.ctrl = true,
            8 => modifiers.alt = true,
            9 => modifiers.mac_cmd = true,
            10 => modifiers.command = true,
            _ => unreachable!(),
        }
        let context = egui::Context::default();
        let _ = context.run(space_input(false, modifiers), |ctx| {
            app.handle_keyboard(ctx);
            assert!(ctx.input(|input| input.key_pressed(egui::Key::Space)));
        });
        assert!(app.is_playing, "Space must be ignored for case {case}");
    }
}

fn arrow_input(key: egui::Key, repeat: bool, modifiers: egui::Modifiers) -> egui::RawInput {
    let mut input = space_input(repeat, modifiers);
    if let egui::Event::Key { key: value, .. } = &mut input.events[0] {
        *value = key;
    }
    input
}

#[test]
fn popup_blocks_media_shortcuts() {
    for key in [
        egui::Key::Space,
        egui::Key::ArrowRight,
        egui::Key::I,
        egui::Key::O,
        egui::Key::R,
        egui::Key::D,
    ] {
        let mut app = video_app();
        app.preview_seconds = 5.0;
        app.is_playing = key == egui::Key::Space;
        let context = egui::Context::default();
        let _ = context.run(arrow_input(key, false, egui::Modifiers::NONE), |ctx| {
            ctx.memory_mut(|memory| memory.open_popup(egui::Id::new("test-popup")));
            app.handle_keyboard(ctx);
        });
        assert_eq!(app.preview_seconds, 5.0);
        assert_eq!(app.is_playing, key == egui::Key::Space);
        assert!(app.split_in.is_none() && app.split_out.is_none());
        assert_eq!(app.items.len(), 1);
    }
}

#[test]
fn restored_workspace_has_left_browser_and_right_preview_without_inspector() {
    let context = egui::Context::default();
    ui::configure(&context);
    for (theme, height) in [(egui::Theme::Light, 760.0), (egui::Theme::Dark, 1800.0)] {
        let mut app = video_app();
        app.failed_thumbnails
            .insert(app.items[0].absolute_path.clone());
        let output = context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1180.0, height),
                )),
                system_theme: Some(theme),
                ..Default::default()
            },
            |ctx| app.show_workspace(ctx),
        );
        assert_eq!(
            context.style().visuals.dark_mode,
            theme == egui::Theme::Dark
        );
        let texts: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some((text.galley.job.text.as_str(), text.pos.x)),
                _ => None,
            })
            .collect();
        let browser = texts.iter().find(|(text, _)| *text == "素材区").unwrap().1;
        let preview = texts.iter().find(|(text, _)| *text == "预览区").unwrap().1;
        assert!(browser < preview);
        assert!(!texts.iter().any(|(text, _)| *text == "检查器"));
        assert!(texts.iter().any(|(text, _)| *text == "批量生成名称"));
        if height > 1000.0 {
            assert!(texts.iter().any(|(text, _)| *text == "分类与镜头标记"));
        }
    }
}

#[test]
fn paused_arrows_step_exact_frames_cancel_old_decoder_and_set_precise_io() {
    let mut app = video_app();
    let control = Arc::new(PlaybackControl::default());
    let (_sender, receiver) = mpsc::sync_channel(2);
    app.playback = Some(PlaybackState {
        control: control.clone(),
        receiver,
    });
    app.preview_seconds = 5.14; // The still preview shows frame 124 at 24 fps.
    app.autoplay_pending = true;
    let context = egui::Context::default();
    let timeline_id = egui::Id::new("test-timeline");
    app.timeline_slider_id = Some(timeline_id);
    let _ = context.run(
        arrow_input(egui::Key::ArrowLeft, false, egui::Modifiers::NONE),
        |ctx| {
            ctx.memory_mut(|memory| memory.request_focus(timeline_id));
            app.handle_keyboard(ctx);
            assert!(!ctx.input(|input| input.key_pressed(egui::Key::ArrowLeft)));
        },
    );
    assert_eq!(app.preview_seconds, 123.0 / 24.0);
    assert!(control.stop.load(Ordering::Relaxed));
    assert!(app.playback.is_none());
    assert!(!app.is_playing);
    assert!(!app.autoplay_pending);
    app.mark_video_range(true);
    for repeat in [false, true] {
        let _ = context.run(
            arrow_input(egui::Key::ArrowRight, repeat, egui::Modifiers::NONE),
            |ctx| app.handle_keyboard(ctx),
        );
    }
    app.mark_video_range(false);
    assert_eq!(
        app.selected_video_range(),
        Some((123.0 / 24.0, 125.0 / 24.0))
    );
}

#[test]
fn arrows_preserve_playback_and_do_not_interfere_with_text_or_dialogs() {
    for case in 0..9 {
        let mut app = video_app();
        app.preview_seconds = 5.0;
        let mut modifiers = egui::Modifiers::NONE;
        match case {
            0 => app.is_playing = true,
            1 => app.text_input_focused = true,
            2 => app.show_rules = true,
            3 => app.show_proxy_location = true,
            4 => app.show_organize_plan = true,
            5 => app.items[0].media_type = folder::MediaType::Image,
            6 => app.selected = None,
            7 => modifiers.shift = true,
            8 => modifiers.command = true,
            _ => unreachable!(),
        }
        let context = egui::Context::default();
        let _ = context.run(
            arrow_input(egui::Key::ArrowRight, false, modifiers),
            |ctx| {
                app.handle_keyboard(ctx);
                assert_eq!(
                    ctx.input(|input| input.key_pressed(egui::Key::ArrowRight)),
                    case != 0,
                    "only playing-video arrows should be consumed, case {case}"
                );
            },
        );
        assert_eq!(app.preview_seconds, 5.0, "case {case}");
        assert_eq!(app.is_playing, case == 0);
    }
}

#[test]
fn frame_steps_clamp_to_visible_end_frames_without_accumulating_roundoff() {
    assert_eq!(stepped_preview_seconds(0.0, 9.0, false), Some(0.0));
    assert_eq!(stepped_preview_seconds(9.0, 9.0, false), Some(214.0 / 24.0));
    assert_eq!(stepped_preview_seconds(9.0, 9.0, true), Some(215.0 / 24.0));
    assert_eq!(
        stepped_preview_seconds(8.99, 9.0, false),
        Some(214.0 / 24.0)
    );
    assert_eq!(stepped_preview_seconds(0.0, 0.01, true), Some(0.0));
    assert_eq!(stepped_preview_seconds(f64::NAN, 9.0, true), None);
    assert_eq!(stepped_preview_seconds(0.0, f64::INFINITY, true), None);
    let mut seconds = 0.0;
    for frame in 1..=240 {
        seconds = stepped_preview_seconds(seconds, 20.0, true).unwrap();
        assert_eq!(seconds, frame as f64 / 24.0);
    }
    for frame in (0..240).rev() {
        seconds = stepped_preview_seconds(seconds, 20.0, false).unwrap();
        assert_eq!(seconds, frame as f64 / 24.0);
    }
}
