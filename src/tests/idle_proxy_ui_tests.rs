use super::*;

fn app_with_range_request() -> FolderApp {
    let mut app = FolderApp::default();
    app.controller.model.items.push(folder::MediaItem {
        relative_path: PathBuf::from("clip.mp4"),
        absolute_path: PathBuf::from("/project/clip.mp4"),
        media_type: folder::MediaType::Video,
        status: folder::MediaStatus::Ready,
        size: 100,
        modified: Some(SystemTime::UNIX_EPOCH),
        metadata: None,
        probe_error: None,
    });
    app.controller.model.selected = Some(0);
    app.controller.proxy_cache = Some(Arc::new(ProxyCache::new(PathBuf::from("/cache"))));
    app.controller.model.buffered_source = app.controller.selected_proxy_source();
    app.controller.buffered_cache = app.controller.proxy_cache.clone();
    app.controller.buffered_generation = 4;
    app.controller.buffered_request = Some((4, 0));
    app
}

fn queue_ranges(app: &FolderApp, ranges: Vec<(f64, f64)>) {
    app.controller
        .worker_sender
        .send(WorkerResult::ProxyRanges(
            app.controller.buffered_generation,
            app.controller.model.buffered_source.clone().unwrap(),
            0,
            Ok(ranges),
        ))
        .unwrap();
}

#[test]
fn completed_proxy_ranges_update_selected_video_and_clip_last_chunk() {
    assert_eq!(format!("{:.1}", buffered_seconds(&[], Some(9.0))), "0.0");
    let mut app = app_with_range_request();
    queue_ranges(&app, vec![(0.0, 2.0), (4.0, 6.0), (8.0, 9.1)]);
    app.controller.poll_workers(&Repaint::default());
    assert_eq!(
        app.controller.model.buffered_ranges,
        [(0.0, 2.0), (4.0, 6.0), (8.0, 9.1)]
    );
    assert_eq!(
        buffered_seconds(&app.controller.model.buffered_ranges, Some(9.0)),
        5.0
    );
    assert_eq!(app.controller.buffered_revision, Some(0));
    assert!(app.controller.buffered_request.is_none());
}

#[test]
fn stale_proxy_ranges_cannot_cross_selection_source_resolution_cache_or_generation() {
    for change in 0..7 {
        let mut app = app_with_range_request();
        queue_ranges(&app, vec![(0.0, 2.0)]);
        match change {
            0 => app.controller.model.selected = None,
            1 => app.controller.model.items[0].absolute_path = PathBuf::from("/project/other.mp4"),
            2 => app.controller.model.items[0].size += 1,
            3 => app.controller.model.items[0].modified = None,
            4 => app.controller.model.preview_available_width = 640.0,
            5 => {
                app.controller.proxy_cache =
                    Some(Arc::new(ProxyCache::new(PathBuf::from("/cache"))))
            }
            6 => app.controller.buffered_generation += 1,
            _ => unreachable!(),
        }
        app.controller.poll_workers(&Repaint::default());
        assert!(
            app.controller.model.buffered_ranges.is_empty(),
            "accepted stale range case {change}"
        );
        assert_eq!(app.controller.buffered_revision, None);
    }
}

#[test]
fn disabling_idle_render_stops_worker_and_reenabling_rebuilds_current_scope() {
    let mut app = app_with_range_request();
    let root = std::env::temp_dir().join(format!(
        "folder-idle-ui-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    ));
    std::fs::create_dir_all(&root).unwrap();
    app.controller.model.project_root = Some(root.clone());
    // The scheduler must remain foreground-blocked: this is a lifecycle
    // test and must not encode fixtures or inspect the user's media.
    app.controller.model.is_playing = true;
    let context = egui::Context::default();
    app.controller.update_idle_proxy(&repaint(&context));
    assert!(app.controller.idle_proxy.is_some());
    assert_eq!(
        app.controller.idle_proxy.as_ref().unwrap().status(),
        IdleProxyStatus::Waiting
    );
    app.controller.set_idle_proxy_enabled(false);
    app.controller.update_idle_proxy(&repaint(&context));
    assert!(app.controller.idle_proxy.is_none());
    assert!(!ProjectConfig::load(&root).unwrap().proxy.idle_render);
    app.controller.model.preview_available_width = 640.0;
    app.controller.set_idle_proxy_enabled(true);
    app.controller.update_idle_proxy(&repaint(&context));
    assert!(app.controller.idle_proxy.is_some());
    assert_eq!(
        app.controller
            .idle_proxy_scope
            .as_ref()
            .unwrap()
            .size
            .height,
        360
    );
    assert!(ProjectConfig::load(&root).unwrap().proxy.idle_render);
    app.controller.model.scanning = true;
    app.controller.update_idle_proxy(&repaint(&context));
    assert!(app.controller.idle_proxy.is_none());
    drop(app);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn selected_buffer_tracks_source_cache_and_size_but_not_natural_playhead_progress() {
    let mut app = app_with_range_request();
    let context = egui::Context::default();
    app.controller.model.preview_path = Some(app.controller.model.items[0].absolute_path.clone());
    app.controller.model.preview_proxy_size = Some(ProxySize::for_preview_width(
        app.controller.model.preview_available_width,
    ));
    // Keep the fake source's worker waiting; no filesystem work belongs in
    // this scope/lifecycle test.
    app.controller.preview_request = Some((app.controller.model.items[0].absolute_path.clone(), 0));
    app.controller.update_selected_proxy(&repaint(&context));
    assert_eq!(
        app.controller
            .selected_proxy_scope
            .as_ref()
            .unwrap()
            .start_chunk,
        0
    );
    app.controller.model.preview_seconds = 5.0;
    app.controller.model.is_playing = true;
    app.controller.update_selected_proxy(&repaint(&context));
    assert_eq!(
        app.controller
            .selected_proxy_scope
            .as_ref()
            .unwrap()
            .start_chunk,
        0
    );
    app.controller.model.items[0].size += 1;
    app.controller.update_selected_proxy(&repaint(&context));
    assert_eq!(
        app.controller
            .selected_proxy_scope
            .as_ref()
            .unwrap()
            .start_chunk,
        2
    );
    assert_eq!(
        app.controller
            .selected_proxy_scope
            .as_ref()
            .unwrap()
            .source
            .source
            .bytes,
        101
    );
    app.controller.proxy_cache = Some(Arc::new(ProxyCache::new(PathBuf::from("/new-cache"))));
    app.controller.update_selected_proxy(&repaint(&context));
    assert!(Arc::ptr_eq(
        &app.controller.selected_proxy_scope.as_ref().unwrap().cache,
        app.controller.proxy_cache.as_ref().unwrap()
    ));
    app.controller.model.preview_available_width = 640.0;
    app.controller.update_selected_proxy(&repaint(&context));
    assert!(
        app.controller.selected_proxy.is_none(),
        "wait until the resized foreground preview is installed"
    );
    app.controller.model.preview_proxy_size = Some(ProxySize::for_preview_width(640.0));
    app.controller.update_selected_proxy(&repaint(&context));
    assert_eq!(
        app.controller
            .selected_proxy_scope
            .as_ref()
            .unwrap()
            .source
            .size
            .height,
        360
    );
    app.controller.model.selected = None;
    app.controller.update_selected_proxy(&repaint(&context));
    assert!(app.controller.selected_proxy.is_none());
}
