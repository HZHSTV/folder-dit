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
            database: root.join("metadata/project.lbug"),
            root,
            project,
        }
    }

    fn app(&self, paths: &[&str]) -> FolderApp {
        let mut app = FolderApp::default();
        app.controller.model.project_root = Some(self.project.clone());
        app.controller.model.tag_path = Some(self.database.clone());
        let category = app
            .controller
            .model
            .tags
            .upsert(rule("自然", TagTree::Category))
            .unwrap();
        let shot = app
            .controller
            .model
            .tags
            .upsert(rule("远景", TagTree::Shot))
            .unwrap();
        for (index, relative) in paths.iter().enumerate() {
            let relative_path = PathBuf::from(relative);
            let absolute_path = self.project.join(&relative_path);
            fs::create_dir_all(absolute_path.parent().unwrap()).unwrap();
            let bytes = format!("original media fixture {index}");
            fs::write(&absolute_path, bytes.as_bytes()).unwrap();
            app.controller.model.items.push(folder::MediaItem {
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
            app.controller
                .model
                .tags
                .apply(&relative_path, category)
                .unwrap();
            app.controller
                .model
                .tags
                .apply(&relative_path, shot)
                .unwrap();
            app.controller
                .model
                .tags
                .manual_dates
                .insert(relative_path, "20260102".into());
        }
        app.controller.model.selected = (!app.controller.model.items.is_empty()).then_some(0);
        app.controller
            .model
            .tags
            .save_project(&self.database)
            .unwrap();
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
        let source = app.controller.model.items[app.controller.model.selected.unwrap()]
            .absolute_path
            .clone();
        let playback = Arc::new(PlaybackControl::default());
        let preview = Arc::new(PlaybackControl::default());
        let cache = Arc::new(ProxyCache::new(fixture.root.join("proxies")));
        let (sender, receiver) = mpsc::sync_channel(2);
        app.controller.playback = Some(PlaybackState {
            control: Arc::clone(&playback),
            receiver,
        });
        app.controller.preview_control = Some(Arc::clone(&preview));
        app.controller.proxy_cache = Some(Arc::clone(&cache));
        app.controller.model.is_playing = true;
        app.controller.model.preview_path = Some(source.clone());
        app.controller.model.preview_seconds = 1.25;
        app.controller.model.loaded_preview_seconds = Some(1.25);
        app.controller.preview_request = Some((source.clone(), 1250));
        app.controller.preview_generation = 42;
        let selected_at = Instant::now();
        let preview_change_at = Instant::now();
        app.controller.selected_at = Some(selected_at);
        app.controller.preview_change_at = Some(preview_change_at);
        let context = egui::Context::default();
        let texture = context.load_texture(
            "label-test-preview",
            egui::ColorImage::filled([1, 1], egui::Color32::WHITE),
            egui::TextureOptions::LINEAR,
        );
        let texture_id = texture.id();
        app.view.preview_texture = Some(texture.clone());
        app.view.playback_texture = Some(texture.clone());
        app.view.thumbnails.insert(source.clone(), texture);
        app.controller.pending_thumbnails.insert(source.clone());
        app.controller.failed_thumbnails.insert(source.clone());
        app.controller
            .pending_probes
            .insert(source.clone(), app.controller.model.scan_generation);
        Self {
            playback,
            preview,
            cache,
            texture: texture_id,
            selected: app.controller.model.selected,
            source,
            selected_at,
            preview_change_at,
            _sender: sender,
        }
    }

    fn assert_unchanged(&self, app: &FolderApp) {
        assert_eq!(app.controller.model.selected, self.selected);
        assert!(app.controller.model.is_playing);
        assert!(Arc::ptr_eq(
            &app.controller.playback.as_ref().unwrap().control,
            &self.playback
        ));
        assert!(Arc::ptr_eq(
            app.controller.preview_control.as_ref().unwrap(),
            &self.preview
        ));
        assert!(Arc::ptr_eq(
            app.controller.proxy_cache.as_ref().unwrap(),
            &self.cache
        ));
        assert!(!self.playback.stop.load(Ordering::Relaxed));
        assert!(!self.preview.stop.load(Ordering::Relaxed));
        assert_eq!(
            app.controller.model.preview_path.as_ref(),
            Some(&self.source)
        );
        assert_eq!(app.controller.model.preview_seconds, 1.25);
        assert_eq!(app.controller.model.loaded_preview_seconds, Some(1.25));
        assert_eq!(
            app.controller.preview_request,
            Some((self.source.clone(), 1250))
        );
        assert_eq!(app.controller.preview_generation, 42);
        assert_eq!(app.controller.selected_at, Some(self.selected_at));
        assert_eq!(
            app.controller.preview_change_at,
            Some(self.preview_change_at)
        );
        assert_eq!(
            app.view.preview_texture.as_ref().unwrap().id(),
            self.texture
        );
        assert_eq!(
            app.view.playback_texture.as_ref().unwrap().id(),
            self.texture
        );
        assert_eq!(app.view.thumbnails.len(), 1);
        assert_eq!(app.view.thumbnails[&self.source].id(), self.texture);
        assert_eq!(
            app.controller.pending_thumbnails,
            HashSet::from([self.source.clone()])
        );
        assert_eq!(
            app.controller.failed_thumbnails,
            HashSet::from([self.source.clone()])
        );
        assert_eq!(
            app.controller.pending_probes,
            std::collections::HashMap::from([(
                self.source.clone(),
                app.controller.model.scan_generation
            )])
        );
    }
}

#[test]
fn selected_label_changes_only_sqlite_mapping_and_preserves_active_session() {
    let fixture = Fixture::new();
    let mut app = fixture.app(&["旅行/clip.JPG", "other.jpg"]);
    let files = fixture.snapshot();
    let items = app.controller.model.items.clone();
    let marks = app.controller.model.tags.marks.clone();
    let session = ActiveSession::install(&mut app, &fixture);

    app.controller.rename_selected();

    let key = Path::new("旅行/clip.JPG");
    assert_eq!(
        app.controller.model.tags.display_label(key),
        Some("20260102_自然_远景_clip.JPG")
    );
    assert_eq!(app.controller.model.tags.display_labels.len(), 1);
    let saved = TagStore::load_project_readonly(&fixture.database).unwrap();
    assert_eq!(
        saved.display_labels,
        app.controller.model.tags.display_labels
    );
    assert_eq!(app.controller.model.items, items);
    assert_eq!(app.controller.model.tags.marks, marks);
    assert_eq!(fixture.snapshot(), files);
    session.assert_unchanged(&app);
}

#[test]
fn bulk_labels_allow_duplicates_without_touching_disk_collisions_or_selection() {
    let fixture = Fixture::new();
    let mut app = fixture.app(&["one/clip.JPG", "two/clip.JPG", "unclassified.jpg"]);
    app.controller
        .model
        .tags
        .marks
        .remove(Path::new("unclassified.jpg"));
    app.controller.model.selected = Some(2);
    app.controller.model.query = "nothing-matches-this-search".into();
    fs::write(
        fixture.project.join("one/20260102_自然_远景_clip.JPG"),
        b"an unrelated existing file with the display name",
    )
    .unwrap();
    let files = fixture.snapshot();
    let items = app.controller.model.items.clone();
    let marks = app.controller.model.tags.marks.clone();
    let session = ActiveSession::install(&mut app, &fixture);

    app.controller.rename_all(&Repaint::default());

    assert_eq!(app.controller.model.tags.display_labels.len(), 2);
    for key in ["one/clip.JPG", "two/clip.JPG"] {
        assert_eq!(
            app.controller.model.tags.display_label(Path::new(key)),
            Some("20260102_自然_远景_clip.JPG")
        );
    }
    assert_eq!(
        app.controller
            .model
            .tags
            .display_label(Path::new("unclassified.jpg")),
        None
    );
    let saved = TagStore::load_project_readonly(&fixture.database).unwrap();
    assert_eq!(
        saved.display_labels,
        app.controller.model.tags.display_labels
    );
    assert_eq!(app.controller.model.items, items);
    assert_eq!(app.controller.model.tags.marks, marks);
    assert_eq!(fixture.snapshot(), files);
    session.assert_unchanged(&app);
}

#[test]
fn alias_and_original_path_remain_searchable_after_reload_and_rescan() {
    let fixture = Fixture::new();
    let mut app = fixture.app(&["旅行/clip.JPG"]);
    app.controller.rename_selected();
    let saved_label = app
        .controller
        .model
        .tags
        .display_label(Path::new("旅行/clip.JPG"))
        .unwrap()
        .to_owned();
    app.controller.model.tags = TagStore::load_project_readonly(&fixture.database).unwrap();
    app.controller.model.items = MediaScanner::new(ScanOptions {
        probe_video: false,
        ..ScanOptions::default()
    })
    .scan(&fixture.project)
    .unwrap()
    .items;

    assert_eq!(app.controller.model.items.len(), 1);
    assert_eq!(
        app.controller.model.items[0].relative_path,
        Path::new("旅行/clip.JPG")
    );
    assert_eq!(
        app.controller.model.items[0].absolute_path,
        fixture.project.join("旅行/clip.JPG")
    );
    assert_eq!(
        app.controller
            .model
            .tags
            .display_label(&app.controller.model.items[0].relative_path),
        Some(saved_label.as_str())
    );
    for query in [saved_label.as_str(), "自然", "CLIP.jpg", "旅行"] {
        app.controller.model.query = query.into();
        assert!(
            app.controller
                .item_matches_search(&app.controller.model.items[0]),
            "query {query:?}"
        );
    }
    app.controller.model.query = "not-present".into();
    assert!(
        !app.controller
            .item_matches_search(&app.controller.model.items[0])
    );
}

#[test]
fn clearing_a_label_restores_original_name_search_without_touching_media_or_session() {
    let fixture = Fixture::new();
    let mut app = fixture.app(&["旅行/clip.JPG"]);
    app.controller.rename_selected();
    let files = fixture.snapshot();
    let items = app.controller.model.items.clone();
    let session = ActiveSession::install(&mut app, &fixture);
    let mut next = app.controller.model.tags.clone();
    next.display_labels
        .remove(&app.controller.model.items[0].relative_path);

    assert!(app.controller.commit_tags(next));

    assert_eq!(
        app.controller
            .model
            .tags
            .display_label(&app.controller.model.items[0].relative_path),
        None
    );
    assert!(
        TagStore::load_project_readonly(&fixture.database)
            .unwrap()
            .display_labels
            .is_empty()
    );
    app.controller.model.query = "自然".into();
    assert!(
        !app.controller
            .item_matches_search(&app.controller.model.items[0])
    );
    app.controller.model.query = "CLIP.jpg".into();
    assert!(
        app.controller
            .item_matches_search(&app.controller.model.items[0])
    );
    assert_eq!(app.controller.model.items, items);
    assert_eq!(fixture.snapshot(), files);
    session.assert_unchanged(&app);
}

#[test]
fn repeated_labels_reuse_legacy_original_stem_without_renaming_legacy_source() {
    let fixture = Fixture::new();
    let mut app = fixture.app(&["20250101_OldScene_original.MOV"]);
    let key = app.controller.model.items[0].relative_path.clone();
    app.controller
        .model
        .tags
        .original_names
        .insert(key.clone(), "original".into());
    let originals = app.controller.model.tags.original_names.clone();
    let files = fixture.snapshot();

    for _ in 0..2 {
        app.controller.rename_selected();
        assert_eq!(
            app.controller.model.tags.display_label(&key),
            Some("20260102_自然_远景_original.MOV")
        );
    }
    app.controller
        .model
        .tags
        .rules
        .iter_mut()
        .find(|rule| rule.tree == TagTree::Category)
        .unwrap()
        .name = "海洋".into();
    app.controller.rename_selected();
    assert_eq!(
        app.controller.model.tags.display_label(&key),
        Some("20260102_海洋_远景_original.MOV")
    );
    assert_eq!(app.controller.model.tags.original_names, originals);
    assert_eq!(app.controller.model.items[0].relative_path, key);
    assert_eq!(fixture.snapshot(), files);
}

#[test]
fn failed_selected_and_bulk_saves_preserve_previous_labels_media_and_session() {
    let fixture = Fixture::new();
    let mut app = fixture.app(&["one/clip.JPG", "two/clip.JPG"]);
    for item in &app.controller.model.items {
        app.controller
            .model
            .tags
            .display_labels
            .insert(item.relative_path.clone(), "previous label.JPG".into());
    }
    app.controller
        .model
        .tags
        .save_project(&fixture.database)
        .unwrap();
    let previous = app.controller.model.tags.display_labels.clone();
    let items = app.controller.model.items.clone();
    let files = fixture.snapshot();
    let bad_database = fixture.root.join("database-is-a-directory");
    fs::create_dir(&bad_database).unwrap();
    app.controller.model.tag_path = Some(bad_database);
    let session = ActiveSession::install(&mut app, &fixture);

    app.controller.rename_selected();
    assert_eq!(app.controller.model.tags.display_labels, previous);
    session.assert_unchanged(&app);
    app.controller.rename_all(&Repaint::default());
    assert_eq!(app.controller.model.tags.display_labels, previous);
    assert_eq!(app.controller.model.items, items);
    assert_eq!(fixture.snapshot(), files);
    assert_eq!(
        TagStore::load_project_readonly(&fixture.database)
            .unwrap()
            .display_labels,
        previous
    );
    session.assert_unchanged(&app);
    app.controller.model.tag_path = None;
}
