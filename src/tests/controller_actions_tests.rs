//! Exercise controller actions without constructing an egui context or a view.
use crate::controller::Controller;
use crate::model::empty_rule;
use folder::preferences::{FileView, ProjectConfig};
use folder::tagging::{TagStore, TagTree};
use std::{fs, path::PathBuf, time::SystemTime};

static FIXTURE_SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "folder-mvc-actions-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            FIXTURE_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        ));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn controller_persists_settings_and_tag_actions_without_a_view() {
    let fixture = Fixture::new();
    let (database, tags) =
        folder::project_storage::open_project_database(&fixture.0, None, None).unwrap();
    let mut controller = Controller::default();
    controller.model.project_root = Some(fixture.0.clone());
    controller.model.tag_path = Some(database.clone());
    controller.model.tags = tags;
    controller.set_autoplay(false);
    controller.set_file_view(FileView::List);
    let config = ProjectConfig::load(&fixture.0).unwrap();
    assert!(!config.autoplay);
    assert_eq!(config.file_view, FileView::List);

    controller.model.draft_rule = empty_rule(TagTree::Category, None);
    controller.model.draft_rule.name = " Nature ".into();
    controller.model.draft_rule.shortcut = Some(" N ".into());
    controller.save_draft_rule();
    let id = controller.model.draft_rule.id;
    assert_ne!(id, 0);
    assert_eq!(controller.model.tags.rules[0].name, "Nature");
    assert_eq!(controller.model.tags.shortcut_target("N"), Some(id));
    for key in ["Ctrl+R", "Cmd+D", "Ctrl+I", "Cmd+O"] {
        controller.model.draft_rule.shortcut = Some(key.into());
        controller.save_draft_rule();
        assert!(
            controller
                .model
                .message
                .contains("Ctrl/Command+R/D/I/O 已用于应用操作")
        );
    }
    let saved = TagStore::load_project_readonly(&database).unwrap();
    assert_eq!(saved.shortcut_target("N"), Some(id));
    assert_eq!(saved.shortcut_target("Ctrl+I"), None);

    let path = PathBuf::from("clip.mov");
    controller.apply_tags(&path, &[id], false).unwrap();
    controller.model.manual_date_input = "20260102".into();
    controller.save_manual_date(&path);
    controller.model.manual_date_input = "20260230".into();
    controller.save_manual_date(&path);
    assert_eq!(
        TagStore::load_project_readonly(&database)
            .unwrap()
            .manual_dates[&path],
        "20260102"
    );
    controller.clear_tag(&path, TagTree::Category);
    let saved = TagStore::load_project_readonly(&database).unwrap();
    assert!(
        saved
            .marks
            .get(&path)
            .is_none_or(|mark| mark.category.is_empty())
    );
}

#[test]
fn decoder_setting_change_retries_failed_video_thumbnails_only() {
    let fixture = Fixture::new();
    let mut controller = Controller::default();
    controller.model.project_root = Some(fixture.0.clone());
    controller.model.preferences.video.decode = folder::preferences::AccelerationMode::Hardware;
    controller.model.preferences.video.encode = folder::preferences::AccelerationMode::Hardware;
    controller.model.items = [
        ("video.mp4", folder::MediaType::Video),
        ("image.jpg", folder::MediaType::Image),
    ]
    .into_iter()
    .map(|(name, media_type)| folder::MediaItem {
        relative_path: PathBuf::from(name),
        absolute_path: fixture.0.join(name),
        media_type,
        status: folder::MediaStatus::Ready,
        size: 1,
        modified: None,
        metadata: None,
        probe_error: None,
    })
    .collect();
    let video = fixture.0.join("video.mp4");
    let image = fixture.0.join("image.jpg");
    controller.failed_thumbnails.insert(video.clone());
    controller.failed_thumbnails.insert(image.clone());

    let mut settings = controller.model.preferences.video;
    settings.encode = folder::preferences::AccelerationMode::Software;
    controller.set_video_acceleration(settings).unwrap();
    assert!(controller.pending_thumbnails.is_empty());
    assert!(controller.failed_thumbnails.contains(&video));

    settings.decode = folder::preferences::AccelerationMode::Software;
    controller.set_video_acceleration(settings).unwrap();
    assert!(controller.pending_thumbnails.contains(&video));
    assert!(!controller.failed_thumbnails.contains(&video));
    assert!(controller.failed_thumbnails.contains(&image));
    assert!(!controller.pending_thumbnails.contains(&image));
    assert_eq!(ProjectConfig::load(&fixture.0).unwrap().video, settings);
}

#[test]
fn organization_moves_categorized_files_without_overwriting_or_losing_metadata() {
    let fixture = Fixture::new();
    for directory in ["imports", "other", "Nature/Close", "uncategorized"] {
        fs::create_dir_all(fixture.0.join(directory)).unwrap();
    }
    fs::write(fixture.0.join("imports/clip.jpg"), b"first").unwrap();
    fs::write(fixture.0.join("other/clip.jpg"), b"second").unwrap();
    fs::write(fixture.0.join("Nature/Close/clip.jpg"), b"existing").unwrap();
    fs::write(fixture.0.join("uncategorized/keep.jpg"), b"keep").unwrap();

    let (database, mut tags) =
        folder::project_storage::open_project_database(&fixture.0, None, None).unwrap();
    let mut rule = empty_rule(TagTree::Category, None);
    rule.name = "Nature".into();
    let category = tags.upsert(rule).unwrap();
    let mut rule = empty_rule(TagTree::Shot, None);
    rule.name = "Close".into();
    let shot = tags.upsert(rule).unwrap();
    for path in ["imports/clip.jpg", "other/clip.jpg"] {
        tags.apply(std::path::Path::new(path), category).unwrap();
        tags.apply(std::path::Path::new(path), shot).unwrap();
        tags.display_labels
            .insert(path.into(), format!("label for {path}"));
    }
    tags.save_project_refresh(&database).unwrap();
    let old_id = tags.media_records[std::path::Path::new("imports/clip.jpg")].id;
    assert!(old_id.is_some());

    let mut controller = Controller::default();
    controller.model.project_root = Some(fixture.0.clone());
    controller.model.tag_path = Some(database.clone());
    controller.model.tags = tags;
    controller.model.items = [
        "imports/clip.jpg",
        "other/clip.jpg",
        "uncategorized/keep.jpg",
    ]
    .into_iter()
    .map(|path| {
        let absolute_path = fixture.0.join(path);
        let metadata = fs::metadata(&absolute_path).unwrap();
        folder::MediaItem {
            relative_path: path.into(),
            absolute_path,
            media_type: folder::MediaType::Image,
            status: folder::MediaStatus::Ready,
            size: metadata.len(),
            modified: metadata.modified().ok(),
            metadata: None,
            probe_error: None,
        }
    })
    .collect();
    controller.prepare_organization();
    assert!(controller.model.show_organize_plan);
    assert_eq!(controller.model.organize_plan.len(), 3);
    assert_eq!(
        controller.model.organize_plan[2].source,
        controller.model.organize_plan[2].destination
    );
    assert_eq!(
        controller.model.organize_plan[0].destination,
        fixture.0.join("Nature/Close/clip_1.jpg")
    );
    assert_eq!(
        controller.model.organize_plan[1].destination,
        fixture.0.join("Nature/Close/clip_2.jpg")
    );

    let repaint = crate::presentation::Repaint::default();
    controller.execute_organization(&repaint).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while controller.organization_running() {
        controller.poll_workers(&repaint);
        assert!(
            std::time::Instant::now() < deadline,
            "organization did not finish"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(
        fs::read(fixture.0.join("Nature/Close/clip.jpg")).unwrap(),
        b"existing"
    );
    assert_eq!(
        fs::read(fixture.0.join("Nature/Close/clip_1.jpg")).unwrap(),
        b"first"
    );
    assert_eq!(
        fs::read(fixture.0.join("Nature/Close/clip_2.jpg")).unwrap(),
        b"second"
    );
    assert_eq!(
        fs::read(fixture.0.join("uncategorized/keep.jpg")).unwrap(),
        b"keep"
    );
    let saved = TagStore::load_project_readonly(&database).unwrap();
    let moved = std::path::Path::new("Nature/Close/clip_1.jpg");
    assert_eq!(saved.media_records[moved].id, old_id);
    assert_eq!(
        saved.display_label(moved),
        Some("label for imports/clip.jpg")
    );
    assert_eq!(saved.marks[moved].category, vec![category]);
    assert_eq!(saved.marks[moved].shot, vec![shot]);
    assert!(
        !saved
            .marks
            .contains_key(std::path::Path::new("imports/clip.jpg"))
    );
}

#[test]
fn playback_speed_change_preserves_source_position_range_and_pause_state() {
    use crate::services::playback::{PlaybackControl, PlaybackState};
    use std::sync::{Arc, atomic::Ordering, mpsc};

    let fixture = Fixture::new();
    for playing in [false, true] {
        let mut controller = Controller::default();
        controller.model.project_root = Some(fixture.0.clone());
        controller.model.preview_seconds = 3.25;
        controller.model.split_in = Some(2.0);
        controller.model.split_out = Some(8.0);
        controller.model.is_playing = playing;
        let control = Arc::new(PlaybackControl::default());
        if !playing {
            control.pause();
        }
        let (_sender, receiver) = mpsc::sync_channel(2);
        controller.playback = Some(PlaybackState {
            control: Arc::clone(&control),
            receiver,
        });
        controller.set_playback_speed(2.0).unwrap();
        assert!(control.stop.load(Ordering::Relaxed));
        assert!(controller.playback.is_none());
        assert_eq!(controller.model.preview_seconds, 3.25);
        assert_eq!(controller.model.split_in, Some(2.0));
        assert_eq!(controller.model.split_out, Some(8.0));
        assert_eq!(controller.model.autoplay_pending, playing);
        assert_eq!(
            ProjectConfig::load(&fixture.0)
                .unwrap()
                .playback_speed
                .multiplier(),
            2.0
        );
    }
}

#[test]
fn playback_speed_change_does_not_replace_invalid_config_or_mutate_on_save_failure() {
    let fixture = Fixture::new();
    let mut controller = Controller::default();
    controller.model.project_root = Some(fixture.0.clone());
    let config_path = ProjectConfig::path(&fixture.0);
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    fs::write(&config_path, b"invalid existing configuration").unwrap();
    controller.model.preview_seconds = 5.0;
    assert!(controller.set_playback_speed(2.0).is_err());
    assert_eq!(
        controller.model.preferences.playback_speed.multiplier(),
        1.0
    );
    assert_eq!(controller.model.preview_seconds, 5.0);
    assert_eq!(
        fs::read(&config_path).unwrap(),
        b"invalid existing configuration"
    );
}

#[test]
fn idle_delay_saves_before_updating_state_and_preserves_invalid_config() {
    let fixture = Fixture::new();
    let mut controller = Controller::default();
    controller.model.project_root = Some(fixture.0.clone());
    controller.model.preview_seconds = 5.0;
    controller.model.is_playing = true;
    controller.set_idle_proxy_delay(60).unwrap();
    assert_eq!(controller.model.preferences.proxy.idle_seconds, 60);
    assert_eq!(
        ProjectConfig::load(&fixture.0).unwrap().proxy.idle_seconds,
        60
    );
    assert_eq!(controller.model.preview_seconds, 5.0);
    assert!(controller.model.is_playing);
    let config_path = ProjectConfig::path(&fixture.0);
    fs::write(&config_path, b"invalid existing configuration").unwrap();
    assert!(controller.set_idle_proxy_delay(30).is_err());
    assert_eq!(controller.model.preferences.proxy.idle_seconds, 60);
    assert_eq!(
        fs::read(&config_path).unwrap(),
        b"invalid existing configuration"
    );
}
