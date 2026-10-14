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
