use super::*;
use std::fs;
use std::sync::atomic::AtomicU64;
use std::time::SystemTime;

static PROJECT_FIXTURE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

struct ProjectFixture(PathBuf);

impl ProjectFixture {
    fn new() -> Self {
        let root = env::temp_dir().join(format!(
            "folder-app-project-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            PROJECT_FIXTURE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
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
fn scanned_images_retain_dimensions_for_resolution_filters_and_reject_stale_results() {
    let fixture = ProjectFixture::new();
    let image_path = fixture.0.join("portrait.png");
    image::RgbImage::new(1080, 1920).save(&image_path).unwrap();
    let (database, tags) =
        folder::project_storage::open_project_database(&fixture.0, None, None).unwrap();
    let mut controller = Controller::default();
    controller.model.project_root = Some(fixture.0.clone());
    controller.model.tag_path = Some(database);
    controller.model.tags = tags;
    controller.scan_current_project(&Repaint::default());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        controller.poll_workers(&Repaint::default());
        if controller
            .model
            .items
            .first()
            .is_some_and(|item| item.metadata.is_some())
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "image dimensions were not loaded"
        );
        thread::sleep(Duration::from_millis(10));
    }
    let metadata = controller.model.items[0].metadata.as_ref().unwrap();
    assert_eq!((metadata.width, metadata.height), (Some(1080), Some(1920)));
    assert!(metadata.frame_rate.is_none() && metadata.duration_seconds.is_none());
    controller.model.filter_expression = Some(
        serde_json::from_value(serde_json::json!({
            "op":"filter", "filters":{"advanced":{"mediaType":"image", "resolution":"full_hd"}}
        }))
        .unwrap(),
    );
    assert_eq!(controller.model.visible_media_indices(), vec![0]);
    let generation = controller.model.scan_generation;
    let map_revision = controller.model.map_revision;
    controller
        .worker_sender
        .send(WorkerResult::ImageValidation(
            generation.wrapping_sub(1),
            image_path.clone(),
            Ok((1, 1)),
        ))
        .unwrap();
    controller.poll_workers(&Repaint::default());
    assert_eq!(controller.model.visible_media_indices(), vec![0]);
    assert_eq!(controller.model.map_revision, map_revision);
    controller
        .worker_sender
        .send(WorkerResult::ImageValidation(
            generation,
            image_path,
            Ok((640, 480)),
        ))
        .unwrap();
    controller.poll_workers(&Repaint::default());
    assert!(controller.model.visible_media_indices().is_empty());
    assert!(controller.model.map_revision > map_revision);
}

#[test]
fn stale_video_probes_cannot_replace_rescanned_metadata_or_clear_pending_work() {
    let mut app = video_app();
    let controller = &mut app.controller;
    controller.model.scan_generation = 2;
    let path = controller.model.items[0].absolute_path.clone();
    let mut metadata = controller.model.items[0].metadata.clone().unwrap();
    metadata.frame_rate = Some(24.0);
    controller.model.items[0].metadata = Some(metadata.clone());
    controller.pending_probes.insert(path.clone(), 2);
    controller.model.filter_expression = Some(
        serde_json::from_value(serde_json::json!({
            "op":"filter", "filters":{"advanced":{"frameRateMin":50.0}}
        }))
        .unwrap(),
    );
    assert!(controller.model.visible_media_indices().is_empty());

    // An earlier scan can complete after the new inventory reused the same path.
    metadata.frame_rate = Some(120.0);
    for result in [
        Ok(metadata.clone()),
        Err(folder::ProbeError::InvalidOutput(
            "old probe failure".into(),
        )),
    ] {
        controller
            .worker_sender
            .send(WorkerResult::Probe(1, path.clone(), result))
            .unwrap();
        controller.poll_workers(&Repaint::default());
        assert_eq!(
            controller.model.items[0]
                .metadata
                .as_ref()
                .unwrap()
                .frame_rate,
            Some(24.0)
        );
        assert!(controller.model.items[0].probe_error.is_none());
        assert!(controller.pending_probes.contains_key(&path));
        assert!(controller.model.visible_media_indices().is_empty());
    }

    metadata.frame_rate = Some(60.0);
    controller
        .worker_sender
        .send(WorkerResult::Probe(2, path.clone(), Ok(metadata)))
        .unwrap();
    controller.poll_workers(&Repaint::default());
    assert_eq!(controller.model.visible_media_indices(), vec![0]);
    assert!(!controller.pending_probes.contains_key(&path));

    controller.pending_probes.insert(path.clone(), 2);
    controller
        .worker_sender
        .send(WorkerResult::Probe(
            2,
            path.clone(),
            Err(folder::ProbeError::InvalidOutput(
                "current probe failure".into(),
            )),
        ))
        .unwrap();
    controller.poll_workers(&Repaint::default());
    assert_eq!(
        controller.model.items[0].probe_error.as_deref(),
        Some("current probe failure")
    );
    assert!(!controller.pending_probes.contains_key(&path));
}

#[test]
fn failed_rescans_retain_probe_ownership_until_the_old_worker_completes() {
    let mut app = video_app();
    let controller = &mut app.controller;
    let root = PathBuf::from("/tmp/probe-generation-fixture");
    controller.model.project_root = Some(root.clone());
    controller.model.scan_generation = 1;
    let path = controller.model.items[0].absolute_path.clone();
    let metadata = controller.model.items[0].metadata.take().unwrap();
    assert_eq!(
        controller.reserve_video_probes(vec![path.clone()]),
        vec![path.clone()]
    );
    for generation in 2..=4 {
        controller.model.scan_generation = generation;
        controller.model.scanning = true;
        controller
            .worker_sender
            .send(WorkerResult::Scan(
                generation,
                root.clone(),
                Err("injected scan failure".into()),
            ))
            .unwrap();
        controller.poll_workers(&Repaint::default());
        assert!(!controller.model.scanning);
        assert_eq!(controller.pending_probes.get(&path), Some(&1));
        // Both preview and scan batches use this admission check. An old
        // queued/running worker still owns the path after every failed rescan.
        assert!(
            controller
                .reserve_video_probes(vec![path.clone()])
                .is_empty()
        );
        assert!(controller.model.items[0].metadata.is_none());
        assert!(controller.model.items[0].probe_error.is_none());
    }
    // Exercise completion/admission without spawning FFmpeg or timing workers.
    assert!(controller.finish_video_probe(1, &path, Ok(metadata.clone())));
    assert!(controller.pending_probes.is_empty());
    assert!(controller.model.items[0].metadata.is_none());
    assert_eq!(
        controller.reserve_video_probes(vec![path.clone(), path.clone()]),
        vec![path.clone()]
    );
    assert_eq!(controller.pending_probes.get(&path), Some(&4));
    assert!(!controller.finish_video_probe(
        1,
        &path,
        Err(folder::ProbeError::InvalidOutput("late old error".into()),)
    ));
    assert_eq!(controller.pending_probes.get(&path), Some(&4));
    assert!(controller.model.items[0].probe_error.is_none());
    assert!(!controller.finish_video_probe(4, &path, Ok(metadata)));
    assert!(controller.pending_probes.is_empty());
    assert!(controller.model.items[0].metadata.is_some());
}

#[test]
fn successful_rescan_waits_for_owned_paths_and_retries_nonselected_sources() {
    let mut app = video_app();
    let controller = &mut app.controller;
    let root = PathBuf::from("/tmp/probe-generation-fixture");
    controller.model.project_root = Some(root.clone());
    controller.model.scan_generation = 1;
    let metadata = controller.model.items[0].metadata.take().unwrap();
    let mut other = controller.model.items[0].clone();
    other.absolute_path = root.join("other.mov");
    other.relative_path = PathBuf::from("other.mov");
    controller.model.items.push(other);
    let paths = controller.missing_video_probe_paths();
    assert_eq!(controller.reserve_video_probes(paths.clone()), paths);
    controller.model.scan_generation = 2;
    controller.model.scanning = true;
    controller
        .worker_sender
        .send(WorkerResult::Scan(
            2,
            root,
            Ok((
                folder::ScanReport {
                    items: controller.model.items.clone(),
                    warnings: vec![],
                },
                vec![],
            )),
        ))
        .unwrap();
    controller.poll_workers(&Repaint::default());
    assert_eq!(controller.model.selected, Some(0));
    assert_eq!(controller.pending_probes.len(), 2);
    assert!(
        paths
            .iter()
            .all(|path| controller.pending_probes.get(path) == Some(&1))
    );
    let unselected = &paths[1];
    assert!(controller.finish_video_probe(1, unselected, Ok(metadata.clone())));
    assert!(controller.model.items[1].metadata.is_none());
    assert_eq!(
        controller.reserve_video_probes(vec![unselected.clone()]),
        vec![unselected.clone()]
    );
    assert!(!controller.finish_video_probe(2, unselected, Ok(metadata)));
    assert!(controller.model.items[1].metadata.is_some());
    assert_eq!(controller.pending_probes.get(&paths[0]), Some(&1));
}

#[test]
fn stale_probe_finishing_during_scan_remains_retryable_after_scan_failure() {
    let mut app = video_app();
    let controller = &mut app.controller;
    controller.model.selected = None;
    controller.model.scan_generation = 1;
    let path = controller.model.items[0].absolute_path.clone();
    let metadata = controller.model.items[0].metadata.take().unwrap();
    controller.reserve_video_probes(vec![path.clone()]);
    controller.model.scan_generation = 2;
    controller.model.scanning = true;
    assert!(!controller.finish_video_probe(1, &path, Ok(metadata.clone())));
    assert!(controller.pending_probes.is_empty());
    assert!(controller.model.items[0].metadata.is_none());
    // ScanErr uses the retained inventory, not just the selected source, when
    // admitting fresh work after clearing the scanning flag.
    controller.model.scanning = false;
    let missing = controller.missing_video_probe_paths();
    assert_eq!(missing, vec![path.clone()]);
    assert_eq!(controller.reserve_video_probes(missing), vec![path.clone()]);
    assert_eq!(controller.pending_probes.get(&path), Some(&2));
    assert!(!controller.finish_video_probe(2, &path, Ok(metadata)));
    assert!(controller.model.items[0].metadata.is_some());
}

#[test]
fn stale_probe_for_a_removed_path_retires_without_retrying() {
    let mut controller = Controller::default();
    let path = PathBuf::from("/tmp/no-longer-imported.mov");
    controller.reserve_video_probes(vec![path.clone()]);
    controller.model.scan_generation = 1;
    assert!(!controller.finish_video_probe(
        0,
        &path,
        Err(folder::ProbeError::InvalidOutput("old failure".into()),)
    ));
    assert!(controller.pending_probes.is_empty());
}

#[test]
fn preview_waits_for_the_scanned_inventory_before_starting_a_video_probe() {
    let fixture = ProjectFixture::new();
    let mut app = video_app();
    let controller = &mut app.controller;
    controller.proxy_cache = Some(Arc::new(ProxyCache::new(fixture.0.join("proxies"))));
    controller.model.items[0].metadata = None;
    controller.model.media_tools_checking = false;
    controller.model.media_tools_error = None;
    controller.model.scanning = true;
    controller.model.autoplay_pending = false;
    controller.model.loaded_preview_seconds = Some(0.0);
    controller.selected_at = Some(Instant::now() - Duration::from_secs(1));
    controller.update_preview(&Repaint::default());
    assert!(controller.pending_probes.is_empty());
    assert!(controller.preview_request.is_none());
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
    tags.save_project_refresh(&database).unwrap();
    let id = tags.media_records[&PathBuf::from("old.mov")].id;
    fs::rename(fixture.0.join("old.mov"), fixture.0.join("new.mov")).unwrap();
    let item = fixture.media("new.mov");
    let identities = scan_media_identities(std::slice::from_ref(&item));
    let mut app = FolderApp::default();
    app.controller.model.project_root = Some(fixture.0.clone());
    app.controller.model.tag_path = Some(database.clone());
    app.controller.model.tags = tags;
    app.controller.model.scan_generation = 7;
    app.controller.model.scanning = true;
    app.controller
        .worker_sender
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
    app.controller.poll_workers(&Repaint::default());
    let saved = TagStore::load_project_readonly(&database).unwrap();
    assert_eq!(
        saved.display_label(std::path::Path::new("new.mov")),
        Some("My clip")
    );
    assert_eq!(saved.media_records[&PathBuf::from("new.mov")].id, id);
    assert!(!saved.media_records.contains_key(&PathBuf::from("old.mov")));
    assert_eq!(app.controller.model.items.len(), 1);
    assert!(!app.controller.model.scanning);
    assert!(app.controller.model.message.contains("已识别 1 个移动文件"));
}

#[test]
fn older_scan_cannot_replace_current_project_inventory() {
    let fixture = ProjectFixture::new();
    let mut app = FolderApp::default();
    app.controller.model.project_root = Some(fixture.0.clone());
    app.controller.model.scan_generation = 2;
    app.controller.model.scanning = true;
    app.controller
        .worker_sender
        .send(WorkerResult::Scan(
            1,
            fixture.0.clone(),
            Ok((folder::ScanReport::default(), vec![])),
        ))
        .unwrap();
    app.controller.poll_workers(&Repaint::default());
    assert!(app.controller.model.scanning);
    assert!(app.controller.model.tag_path.is_none());
    assert_eq!(app.controller.model.map_revision, 0);
}

#[test]
fn later_scans_show_current_status_and_preserve_the_organization_report() {
    let fixture = ProjectFixture::new();
    let (database, tags) =
        folder::project_storage::open_project_database(&fixture.0, None, None).unwrap();
    let mut controller = Controller::default();
    controller.model.project_root = Some(fixture.0.clone());
    controller.model.tag_path = Some(database);
    controller.model.tags = tags;
    let report = "目录整理完成：移动 2 个，失败 0 个；已完成的移动和标签已保留";
    controller.model.organization_report = Some(report.into());
    controller.model.message = report.into();

    // The first scan follows organization; later refreshes must report their
    // own success or failure without reintroducing the old operation status.
    for (result, expected) in [
        (
            Ok((folder::ScanReport::default(), vec![])),
            "扫描完成：0 个素材",
        ),
        (
            Err("injected scan failure".into()),
            "扫描失败：injected scan failure",
        ),
        (
            Ok((folder::ScanReport::default(), vec![])),
            "扫描完成：0 个素材",
        ),
    ] {
        let previous_map_revision = controller.model.map_revision;
        let changes_media = result.is_ok();
        controller.model.scanning = true;
        controller.model.scan_generation += 1;
        controller
            .worker_sender
            .send(WorkerResult::Scan(
                controller.model.scan_generation,
                fixture.0.clone(),
                result,
            ))
            .unwrap();
        controller.poll_workers(&Repaint::default());
        assert_eq!(
            controller.model.map_revision > previous_map_revision,
            changes_media
        );
        assert!(!controller.model.scanning);
        assert_eq!(controller.model.message, expected);
        assert_eq!(
            controller.model.organization_report.as_deref(),
            Some(report)
        );
    }
}

fn video_app() -> FolderApp {
    let mut app = FolderApp::default();
    let absolute_path = PathBuf::from("/tmp/range-fixture.mov");
    app.controller.model.items.push(folder::MediaItem {
        relative_path: PathBuf::from("range-fixture.mov"),
        absolute_path: absolute_path.clone(),
        media_type: folder::MediaType::Video,
        status: folder::MediaStatus::Ready,
        size: 123,
        modified: None,
        metadata: Some(folder::MediaMetadata {
            duration_seconds: Some(20.0),
            frame_rate: None,
            width: Some(640),
            height: Some(360),
            video_codec: Some("h264".into()),
            audio_codec: None,
            has_audio: false,
            capture_time: None,
        }),
        probe_error: None,
    });
    app.controller.model.selected = Some(0);
    app.controller.model.preview_path = Some(absolute_path);
    app.controller.model.show_proxy_location = false;
    app
}

#[test]
fn range_markers_swap_reversed_points_and_reject_equal_or_incomplete_range() {
    let mut app = video_app();
    app.controller.model.preview_seconds = 4.25;
    app.controller.mark_video_range(true);
    assert_eq!(app.controller.selected_video_range(), None);
    app.controller.model.preview_seconds = 2.0;
    app.controller.mark_video_range(false);
    assert_eq!(app.controller.selected_video_range(), Some((2.0, 4.25)));
    assert!(app.controller.model.message.contains("已自动交换"));
    app.controller.model.preview_seconds = 6.0;
    app.controller.mark_video_range(true);
    assert_eq!(app.controller.selected_video_range(), Some((4.25, 6.0)));
    app.controller.model.preview_seconds = 4.25;
    app.controller.mark_video_range(false);
    assert_eq!(
        app.controller.selected_video_range(),
        None,
        "equal points cannot export"
    );
    app.controller.model.preview_seconds = 11.5;
    app.controller.mark_video_range(false);
    assert_eq!(app.controller.selected_video_range(), Some((4.25, 11.5)));
    let mut other = app.controller.model.items[0].clone();
    other.absolute_path = PathBuf::from("/tmp/other-video.mov");
    app.controller.model.items.push(other);
    app.controller.model.selected = Some(1);
    assert_eq!(
        app.controller.selected_video_range(),
        None,
        "a different video must not inherit the previous range"
    );
    app.controller.model.selected = Some(0);
    app.controller.model.items[0].media_type = folder::MediaType::Image;
    assert_eq!(app.controller.selected_video_range(), None);
}

#[test]
fn timeline_focus_keeps_plain_labels_scoped_to_the_active_dimension() {
    let fixture = ProjectFixture::new();
    let mut app = video_app();
    let (database, mut tags) =
        folder::project_storage::open_project_database(&fixture.0, None, None).unwrap();
    for tree in [TagTree::Category, TagTree::Shot] {
        for key in ["A", "I", "O"] {
            let mut rule = crate::model::empty_rule(tree, None);
            rule.name = key.into();
            rule.shortcut = Some(key.into());
            tags.upsert(rule).unwrap();
        }
    }
    tags.save_project_refresh(&database).unwrap();
    app.controller.model.tags = tags;
    app.controller.model.project_root = Some(fixture.0.clone());
    app.controller.model.tag_path = Some(database);
    let path = app.controller.model.items[0].relative_path.clone();
    let context = egui::Context::default();
    let timeline_id = egui::Id::new("label-test-timeline");
    app.view.timeline_slider_id = Some(timeline_id);
    for (tree, expected_tree) in [
        (TagTree::Category, TagTree::Category),
        (TagTree::Shot, TagTree::Shot),
        (TagTree::Dimension(999), TagTree::Category),
    ] {
        app.view.active_dimension = Some(tree);
        for key in [egui::Key::A, egui::Key::I, egui::Key::O] {
            let _ = context.run(arrow_input(key, false, egui::Modifiers::NONE), |ctx| {
                ctx.memory_mut(|memory| memory.request_focus(timeline_id));
                app.handle_keyboard(ctx);
            });
            let expected = app
                .controller
                .model
                .tags
                .shortcut_target_in(expected_tree, key.name())
                .unwrap();
            assert_eq!(
                app.controller.model.tags.marks[&path].path(expected_tree),
                &[expected]
            );
            assert_eq!(app.view.active_dimension, Some(expected_tree));
            assert!(app.controller.model.split_in.is_none());
            assert!(app.controller.model.split_out.is_none());
            let mut released = arrow_input(key, false, egui::Modifiers::NONE);
            if let egui::Event::Key { pressed, .. } = &mut released.events[0] {
                *pressed = false;
            }
            let _ = context.run(released, |_| {});
        }
    }
}

#[test]
fn classifying_advances_panes_and_repeating_the_shortcut_clears_the_original_pane() {
    let fixture = ProjectFixture::new();
    let mut app = video_app();
    let (database, mut tags) =
        folder::project_storage::open_project_database(&fixture.0, None, None).unwrap();
    for (tree, key) in [(TagTree::Category, "A"), (TagTree::Shot, "B")] {
        let mut rule = crate::model::empty_rule(tree, None);
        rule.name = key.into();
        rule.shortcut = Some(key.into());
        tags.upsert(rule).unwrap();
    }
    tags.save_project_refresh(&database).unwrap();
    app.controller.model.tags = tags;
    app.controller.model.project_root = Some(fixture.0.clone());
    app.controller.model.tag_path = Some(database);
    let path = app.controller.model.items[0].relative_path.clone();
    let mut other = app.controller.model.items[0].clone();
    other.relative_path = "other.mp4".into();
    other.absolute_path = fixture.0.join("other.mp4");
    app.controller.model.items.push(other);
    let context = egui::Context::default();
    let press = |app: &mut crate::view::FolderApp, key| {
        let _ = context.run(arrow_input(key, false, egui::Modifiers::NONE), |ctx| {
            app.handle_keyboard(ctx)
        });
        let mut release = arrow_input(key, false, egui::Modifiers::NONE);
        if let egui::Event::Key { pressed, .. } = &mut release.events[0] {
            *pressed = false;
        }
        let _ = context.run(release, |_| {});
    };
    press(&mut app, egui::Key::A);
    assert_eq!(app.view.active_dimension, Some(TagTree::Shot));
    press(&mut app, egui::Key::A);
    assert!(
        app.controller
            .model
            .tags
            .marks
            .get(&path)
            .is_none_or(|mark| mark.category.is_empty())
    );
    assert_eq!(app.view.active_dimension, Some(TagTree::Category));
    press(&mut app, egui::Key::A);
    press(&mut app, egui::Key::B);
    assert_eq!(app.controller.model.selected, Some(0));
    assert_eq!(app.view.active_dimension, Some(TagTree::Shot));
    press(&mut app, egui::Key::ArrowDown);
    assert_eq!(app.controller.model.selected, Some(1));
    press(&mut app, egui::Key::A);
    assert_eq!(app.view.active_dimension, Some(TagTree::Shot));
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
        app.controller.model.preview_seconds = seconds;
        app.view.text_input_focused = typing;
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            }],
            ..Default::default()
        };
        let _ = context.run(input, |ctx| app.handle_keyboard(ctx));
        if typing {
            assert!(app.controller.model.split_out.is_none());
        }
        let _ = context.run(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::CTRL,
                }],
                ..Default::default()
            },
            |_| {},
        );
    }
    assert_eq!(app.controller.selected_video_range(), Some((3.0, 12.0)));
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
    app.controller.playback = Some(PlaybackState {
        control: control.clone(),
        receiver,
    });
    app.controller.model.is_playing = true;
    app.controller.model.preview_seconds = 5.25;
    let context = egui::Context::default();
    let timeline_id = egui::Id::new("test-timeline");
    app.view.timeline_slider_id = Some(timeline_id);
    let _ = context.run(space_input(false, egui::Modifiers::NONE), |ctx| {
        ctx.memory_mut(|memory| memory.request_focus(timeline_id));
        app.handle_keyboard(ctx);
        assert!(!ctx.input(|input| input.key_pressed(egui::Key::Space)));
    });
    assert!(!app.controller.model.is_playing);
    assert!(*control.paused.lock().unwrap());
    let _ = context.run(space_input(true, egui::Modifiers::NONE), |ctx| {
        app.handle_keyboard(ctx);
        assert!(!ctx.input(|input| input.key_pressed(egui::Key::Space)));
    });
    assert!(
        !app.controller.model.is_playing,
        "holding Space must not resume playback"
    );
    let mut release = space_input(false, egui::Modifiers::NONE);
    if let egui::Event::Key { pressed, .. } = &mut release.events[0] {
        *pressed = false;
    }
    let _ = context.run(release, |_| {});
    let _ = context.run(space_input(false, egui::Modifiers::NONE), |ctx| {
        app.handle_keyboard(ctx);
    });
    assert!(app.controller.model.is_playing);
    assert!(!*control.paused.lock().unwrap());
    assert_eq!(
        app.controller.model.preview_seconds, 5.25,
        "resume must preserve the playhead"
    );
}

#[test]
fn space_respects_text_dialogs_modifiers_and_video_selection() {
    for case in 0..11 {
        let mut app = video_app();
        app.controller.model.is_playing = true;
        let mut modifiers = egui::Modifiers::NONE;
        match case {
            0 => app.view.text_input_focused = true,
            1 => app.controller.model.show_rules = true,
            2 => app.controller.model.show_proxy_location = true,
            3 => app.controller.model.show_organize_plan = true,
            4 => app.controller.model.items[0].media_type = folder::MediaType::Image,
            5 => app.controller.model.selected = None,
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
        assert!(
            app.controller.model.is_playing,
            "Space must be ignored for case {case}"
        );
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
fn paused_arrows_step_exact_frames_cancel_old_decoder_and_set_precise_io() {
    let mut app = video_app();
    let control = Arc::new(PlaybackControl::default());
    let (_sender, receiver) = mpsc::sync_channel(2);
    app.controller.playback = Some(PlaybackState {
        control: control.clone(),
        receiver,
    });
    app.controller.model.preview_seconds = 5.14; // The still preview shows frame 124 at 24 fps.
    app.controller.model.autoplay_pending = true;
    let context = egui::Context::default();
    let timeline_id = egui::Id::new("test-timeline");
    app.view.timeline_slider_id = Some(timeline_id);
    let _ = context.run(
        arrow_input(egui::Key::ArrowLeft, false, egui::Modifiers::NONE),
        |ctx| {
            ctx.memory_mut(|memory| memory.request_focus(timeline_id));
            app.handle_keyboard(ctx);
            assert!(!ctx.input(|input| input.key_pressed(egui::Key::ArrowLeft)));
        },
    );
    assert_eq!(app.controller.model.preview_seconds, 123.0 / 24.0);
    assert!(control.stop.load(Ordering::Relaxed));
    assert!(app.controller.playback.is_none());
    assert!(!app.controller.model.is_playing);
    assert!(!app.controller.model.autoplay_pending);
    app.controller.mark_video_range(true);
    for repeat in [false, true] {
        let _ = context.run(
            arrow_input(egui::Key::ArrowRight, repeat, egui::Modifiers::NONE),
            |ctx| app.handle_keyboard(ctx),
        );
    }
    app.controller.mark_video_range(false);
    assert_eq!(
        app.controller.selected_video_range(),
        Some((123.0 / 24.0, 125.0 / 24.0))
    );
}

#[test]
fn arrows_preserve_playback_and_do_not_interfere_with_text_or_dialogs() {
    for case in 0..9 {
        let mut app = video_app();
        app.controller.model.preview_seconds = 5.0;
        let mut modifiers = egui::Modifiers::NONE;
        match case {
            0 => app.controller.model.is_playing = true,
            1 => app.view.text_input_focused = true,
            2 => app.controller.model.show_rules = true,
            3 => app.controller.model.show_proxy_location = true,
            4 => app.controller.model.show_organize_plan = true,
            5 => app.controller.model.items[0].media_type = folder::MediaType::Image,
            6 => app.controller.model.selected = None,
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
        assert_eq!(app.controller.model.preview_seconds, 5.0, "case {case}");
        assert_eq!(app.controller.model.is_playing, case == 0);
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
