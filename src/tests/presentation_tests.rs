use super::*;

fn frame(size: [usize; 2], value: u8) -> DecodedImage {
    DecodedImage {
        size,
        rgba: vec![value; size[0] * size[1] * 4],
    }
}

#[test]
fn decoded_frames_upload_once_and_clear_when_controller_invalidates_them() {
    let context = egui::Context::default();
    let mut app = FolderApp::default();
    let path = PathBuf::from("fixture.png");
    app.controller.model.preview_image = Some(frame([4, 2], 255));
    app.controller.model.playback_image = Some(frame([4, 2], 128));
    app.controller
        .model
        .thumbnails
        .insert(path.clone(), frame([2, 1], 64));
    app.sync_textures(&context);
    let playback_id = app.view.playback_texture.as_ref().unwrap().id();
    assert_eq!(app.view.preview_texture.as_ref().unwrap().size(), [4, 2]);
    assert_eq!(app.view.thumbnails[&path].size(), [2, 1]);
    assert!(
        app.controller
            .model
            .preview_image
            .as_ref()
            .unwrap()
            .rgba
            .is_empty()
    );
    assert!(
        app.controller
            .model
            .playback_image
            .as_ref()
            .unwrap()
            .rgba
            .is_empty()
    );
    assert!(app.controller.model.thumbnails[&path].rgba.is_empty());
    app.sync_textures(&context);
    assert_eq!(
        app.view.playback_texture.as_ref().unwrap().id(),
        playback_id
    );

    app.controller.model.playback_image = Some(frame([8, 4], 32));
    app.sync_textures(&context);
    assert_eq!(
        app.view.playback_texture.as_ref().unwrap().id(),
        playback_id
    );
    assert_eq!(app.view.playback_texture.as_ref().unwrap().size(), [8, 4]);

    app.controller.model.preview_image = None;
    app.controller.model.playback_image = None;
    app.controller.model.thumbnails.clear();
    app.sync_textures(&context);
    assert!(app.view.preview_texture.is_none());
    assert!(app.view.playback_texture.is_none());
    assert!(app.view.thumbnails.is_empty());
}

#[test]
fn worker_repaint_adapter_preserves_immediate_and_delayed_wakeups() {
    let delays = Arc::new(std::sync::Mutex::new(Vec::new()));
    let received = Arc::clone(&delays);
    let repaint = Repaint::new(move |delay| received.lock().unwrap().push(delay));
    let worker_repaint = repaint.clone();
    thread::spawn(move || worker_repaint.request_repaint())
        .join()
        .unwrap();
    repaint.request_repaint_after(Duration::from_millis(150));
    assert_eq!(
        *delays.lock().unwrap(),
        vec![Duration::ZERO, Duration::from_millis(150)]
    );
}
