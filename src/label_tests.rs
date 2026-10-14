use super::*;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicU64;
use std::time::SystemTime;

static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    root: PathBuf,
    project: PathBuf,
    database: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "folder-label-test-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed),
        ));
        let project = root.join("media");
        fs::create_dir_all(&project).unwrap();
        Self {
            database: root.join("metadata/project.sqlite3"),
            root,
            project,
        }
    }

    fn app(&self, paths: &[&str]) -> FolderApp {
        let mut app = FolderApp::default();
        app.project_root = Some(self.project.clone());
        app.tag_path = Some(self.database.clone());
        let category = app.tags.upsert(rule("自然", TagTree::Category)).unwrap();
        let shot = app.tags.upsert(rule("远景", TagTree::Shot)).unwrap();
        for (index, relative) in paths.iter().enumerate() {
            let relative_path = PathBuf::from(relative);
            let absolute_path = self.project.join(&relative_path);
            fs::create_dir_all(absolute_path.parent().unwrap()).unwrap();
            let bytes = format!("original media fixture {index}");
            fs::write(&absolute_path, bytes.as_bytes()).unwrap();
            app.items.push(folder::MediaItem {
                relative_path: relative_path.clone(),
                absolute_path,
                media_type: folder::MediaType::Image,
                status: folder::MediaStatus::Ready,
                size: bytes.len() as u64,
                // Exercise the manual-date fallback without depending on today's date.
                modified: None,
                metadata: None,
                probe_error: None,
            });
            app.tags.apply(&relative_path, category).unwrap();
            app.tags.apply(&relative_path, shot).unwrap();
            app.tags
                .manual_dates
                .insert(relative_path, "20260102".into());
        }
        app.selected = (!app.items.is_empty()).then_some(0);
        app.tags.save_sqlite(&self.database).unwrap();
        app
    }

    fn snapshot(&self) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
        fn visit(
            root: &Path,
            directory: &Path,
            files: &mut BTreeMap<PathBuf, (Vec<u8>, SystemTime)>,
        ) {
            for entry in fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                let metadata = fs::metadata(&path).unwrap();
                if metadata.is_dir() {
                    visit(root, &path, files);
                } else {
                    files.insert(
                        path.strip_prefix(root).unwrap().to_path_buf(),
                        (fs::read(&path).unwrap(), metadata.modified().unwrap()),
                    );
                }
            }
        }
        let mut files = BTreeMap::new();
        visit(&self.project, &self.project, &mut files);
        files
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn rule(name: &str, tree: TagTree) -> TagRule {
    TagRule {
        id: 0,
        tree,
        parent: None,
        name: name.into(),
        shortcut: None,
        order: 0,
        ignore_short_media: None,
    }
}

struct ActiveSession {
    playback: Arc<PlaybackControl>,
    preview: Arc<PlaybackControl>,
    cache: Arc<ProxyCache>,
    texture: egui::TextureId,
    selected: Option<usize>,
    source: PathBuf,
    selected_at: Instant,
    preview_change_at: Instant,
    // Keep the synthetic playback channel connected without launching a worker.
    _sender: SyncSender<PlaybackEvent>,
}

impl ActiveSession {
    fn install(app: &mut FolderApp, fixture: &Fixture) -> Self {
        let source = app.items[app.selected.unwrap()].absolute_path.clone();
        let playback = Arc::new(PlaybackControl::default());
        let preview = Arc::new(PlaybackControl::default());
        let cache = Arc::new(ProxyCache::new(fixture.root.join("proxies")));
        let (sender, receiver) = mpsc::sync_channel(2);
        app.playback = Some(PlaybackState {
            control: Arc::clone(&playback),
            receiver,
        });
        app.preview_control = Some(Arc::clone(&preview));
        app.proxy_cache = Some(Arc::clone(&cache));
        app.is_playing = true;
        app.preview_path = Some(source.clone());
        app.preview_seconds = 1.25;
        app.loaded_preview_seconds = Some(1.25);
        app.preview_request = Some((source.clone(), 1250));
        app.preview_generation = 42;
        let selected_at = Instant::now();
        let preview_change_at = Instant::now();
        app.selected_at = Some(selected_at);
        app.preview_change_at = Some(preview_change_at);
        let context = egui::Context::default();
        let texture = context.load_texture(
            "label-test-preview",
            egui::ColorImage::new([1, 1], egui::Color32::WHITE),
            egui::TextureOptions::LINEAR,
        );
        let texture_id = texture.id();
        app.preview_texture = Some(texture.clone());
        app.playback_texture = Some(texture.clone());
        app.thumbnails.insert(source.clone(), texture);
        app.pending_thumbnails.insert(source.clone());
        app.failed_thumbnails.insert(source.clone());
        app.pending_probes.insert(source.clone());
        Self {
            playback,
            preview,
            cache,
            texture: texture_id,
            selected: app.selected,
            source,
            selected_at,
            preview_change_at,
            _sender: sender,
        }
    }

    fn assert_unchanged(&self, app: &FolderApp) {
        assert_eq!(app.selected, self.selected);
        assert!(app.is_playing);
        assert!(Arc::ptr_eq(
            &app.playback.as_ref().unwrap().control,
            &self.playback
        ));
        assert!(Arc::ptr_eq(
            app.preview_control.as_ref().unwrap(),
            &self.preview
        ));
        assert!(Arc::ptr_eq(app.proxy_cache.as_ref().unwrap(), &self.cache));
        assert!(!self.playback.stop.load(Ordering::Relaxed));
        assert!(!self.preview.stop.load(Ordering::Relaxed));
        assert_eq!(app.preview_path.as_ref(), Some(&self.source));
        assert_eq!(app.preview_seconds, 1.25);
        assert_eq!(app.loaded_preview_seconds, Some(1.25));
        assert_eq!(app.preview_request, Some((self.source.clone(), 1250)));
        assert_eq!(app.preview_generation, 42);
        assert_eq!(app.selected_at, Some(self.selected_at));
        assert_eq!(app.preview_change_at, Some(self.preview_change_at));
        assert_eq!(app.preview_texture.as_ref().unwrap().id(), self.texture);
        assert_eq!(app.playback_texture.as_ref().unwrap().id(), self.texture);
        assert_eq!(app.thumbnails.len(), 1);
        assert_eq!(app.thumbnails[&self.source].id(), self.texture);
        assert_eq!(app.pending_thumbnails, HashSet::from([self.source.clone()]));
        assert_eq!(app.failed_thumbnails, HashSet::from([self.source.clone()]));
        assert_eq!(app.pending_probes, HashSet::from([self.source.clone()]));
    }
}

#[test]
fn selected_label_changes_only_sqlite_mapping_and_preserves_active_session() {
    let fixture = Fixture::new();
    let mut app = fixture.app(&["旅行/clip.JPG", "other.jpg"]);
    let files = fixture.snapshot();
    let items = app.items.clone();
    let marks = app.tags.marks.clone();
    let session = ActiveSession::install(&mut app, &fixture);

    app.rename_selected();

    let key = Path::new("旅行/clip.JPG");
    assert_eq!(
        app.tags.display_label(key),
        Some("20260102_自然_远景_clip.JPG")
    );
    assert_eq!(app.tags.display_labels.len(), 1);
    let saved = TagStore::load_sqlite_readonly(&fixture.database).unwrap();
    assert_eq!(saved.display_labels, app.tags.display_labels);
    assert_eq!(app.items, items);
    assert_eq!(app.tags.marks, marks);
    assert_eq!(fixture.snapshot(), files);
    session.assert_unchanged(&app);
}

#[test]
fn bulk_labels_allow_duplicates_without_touching_disk_collisions_or_selection() {
    let fixture = Fixture::new();
    let mut app = fixture.app(&["one/clip.JPG", "two/clip.JPG", "unclassified.jpg"]);
    app.tags.marks.remove(Path::new("unclassified.jpg"));
    app.selected = Some(2);
    app.query = "nothing-matches-this-search".into();
    fs::write(
        fixture.project.join("one/20260102_自然_远景_clip.JPG"),
        b"an unrelated existing file with the display name",
    )
    .unwrap();
    let files = fixture.snapshot();
    let items = app.items.clone();
    let marks = app.tags.marks.clone();
    let session = ActiveSession::install(&mut app, &fixture);

    app.rename_all(&egui::Context::default());

    assert_eq!(app.tags.display_labels.len(), 2);
    for key in ["one/clip.JPG", "two/clip.JPG"] {
        assert_eq!(
            app.tags.display_label(Path::new(key)),
            Some("20260102_自然_远景_clip.JPG")
        );
    }
    assert_eq!(app.tags.display_label(Path::new("unclassified.jpg")), None);
    let saved = TagStore::load_sqlite_readonly(&fixture.database).unwrap();
    assert_eq!(saved.display_labels, app.tags.display_labels);
    assert_eq!(app.items, items);
    assert_eq!(app.tags.marks, marks);
    assert_eq!(fixture.snapshot(), files);
    session.assert_unchanged(&app);
}

#[test]
fn alias_and_original_path_remain_searchable_after_reload_and_rescan() {
    let fixture = Fixture::new();
    let mut app = fixture.app(&["旅行/clip.JPG"]);
    app.rename_selected();
    let saved_label = app
        .tags
        .display_label(Path::new("旅行/clip.JPG"))
        .unwrap()
        .to_owned();
    app.tags = TagStore::load_sqlite_readonly(&fixture.database).unwrap();
    app.items = MediaScanner::new(ScanOptions {
        probe_video: false,
        ..ScanOptions::default()
    })
    .scan(&fixture.project)
    .unwrap()
    .items;

    assert_eq!(app.items.len(), 1);
    assert_eq!(app.items[0].relative_path, Path::new("旅行/clip.JPG"));
    assert_eq!(
        app.items[0].absolute_path,
        fixture.project.join("旅行/clip.JPG")
    );
    assert_eq!(
        app.tags.display_label(&app.items[0].relative_path),
        Some(saved_label.as_str())
    );
    for query in [saved_label.as_str(), "自然", "CLIP.jpg", "旅行"] {
        app.query = query.into();
        assert!(app.item_matches_search(&app.items[0]), "query {query:?}");
    }
    app.query = "not-present".into();
    assert!(!app.item_matches_search(&app.items[0]));
}

#[test]
fn clearing_a_label_restores_original_name_search_without_touching_media_or_session() {
    let fixture = Fixture::new();
    let mut app = fixture.app(&["旅行/clip.JPG"]);
    app.rename_selected();
    let files = fixture.snapshot();
    let items = app.items.clone();
    let session = ActiveSession::install(&mut app, &fixture);
    let mut next = app.tags.clone();
    next.display_labels.remove(&app.items[0].relative_path);

    assert!(app.commit_tags(next));

    assert_eq!(app.tags.display_label(&app.items[0].relative_path), None);
    assert!(
        TagStore::load_sqlite_readonly(&fixture.database)
            .unwrap()
            .display_labels
            .is_empty()
    );
    app.query = "自然".into();
    assert!(!app.item_matches_search(&app.items[0]));
    app.query = "CLIP.jpg".into();
    assert!(app.item_matches_search(&app.items[0]));
    assert_eq!(app.items, items);
    assert_eq!(fixture.snapshot(), files);
    session.assert_unchanged(&app);
}

#[test]
fn repeated_labels_reuse_legacy_original_stem_without_renaming_legacy_source() {
    let fixture = Fixture::new();
    let mut app = fixture.app(&["20250101_OldScene_original.MOV"]);
    let key = app.items[0].relative_path.clone();
    app.tags
        .original_names
        .insert(key.clone(), "original".into());
    let originals = app.tags.original_names.clone();
    let files = fixture.snapshot();

    for _ in 0..2 {
        app.rename_selected();
        assert_eq!(
            app.tags.display_label(&key),
            Some("20260102_自然_远景_original.MOV")
        );
    }
    app.tags
        .rules
        .iter_mut()
        .find(|rule| rule.tree == TagTree::Category)
        .unwrap()
        .name = "海洋".into();
    app.rename_selected();
    assert_eq!(
        app.tags.display_label(&key),
        Some("20260102_海洋_远景_original.MOV")
    );
    assert_eq!(app.tags.original_names, originals);
    assert_eq!(app.items[0].relative_path, key);
    assert_eq!(fixture.snapshot(), files);
}

#[test]
fn failed_selected_and_bulk_saves_preserve_previous_labels_media_and_session() {
    let fixture = Fixture::new();
    let mut app = fixture.app(&["one/clip.JPG", "two/clip.JPG"]);
    for item in &app.items {
        app.tags
            .display_labels
            .insert(item.relative_path.clone(), "previous label.JPG".into());
    }
    app.tags.save_sqlite(&fixture.database).unwrap();
    let previous = app.tags.display_labels.clone();
    let items = app.items.clone();
    let files = fixture.snapshot();
    let bad_database = fixture.root.join("database-is-a-directory");
    fs::create_dir(&bad_database).unwrap();
    app.tag_path = Some(bad_database);
    let session = ActiveSession::install(&mut app, &fixture);

    app.rename_selected();
    assert_eq!(app.tags.display_labels, previous);
    session.assert_unchanged(&app);
    app.rename_all(&egui::Context::default());
    assert_eq!(app.tags.display_labels, previous);
    assert_eq!(app.items, items);
    assert_eq!(fixture.snapshot(), files);
    assert_eq!(
        TagStore::load_sqlite_readonly(&fixture.database)
            .unwrap()
            .display_labels,
        previous
    );
    session.assert_unchanged(&app);
    app.tag_path = None;
}
