use super::*;
// New writes reject duplicate siblings; legacy databases remain readable until
// an explicit merge remaps their existing media endpoints.
#[test]
fn duplicate_siblings_reject_new_writes_but_legacy_merges_preserve_endpoints() {
    let fixture = Fixture::new();
    let rule = |id, parent, name: &str| TagRule {
        id,
        parent,
        name: name.into(),
        tree: TagTree::Category,
        shortcut: None,
        order: 0,
        ignore_short_media: None,
    };
    let mut store = TagStore::default();
    let root = store.upsert(rule(0, None, "Nature")).unwrap();
    assert!(store.upsert(rule(0, None, " nature ")).is_err());
    let child = store.upsert(rule(0, Some(root), "Nature")).unwrap();
    let mut shot = rule(0, None, "Nature");
    shot.tree = TagTree::Shot;
    assert!(store.upsert(shot).is_ok());
    let other = store.upsert(rule(0, None, "Other")).unwrap();
    assert!(store.upsert(rule(other, None, "NATURE")).is_err());
    store.rules.extend([
        rule(50, None, " nature "),
        rule(51, Some(50), "Nature"),
        rule(52, Some(51), "Birds"),
    ]);
    store.marks.insert(
        "one.mov".into(),
        TagMark {
            category: vec![50, 51, 52],
            shot: vec![],
            ..TagMark::default()
        },
    );
    store.marks.insert(
        "two.mov".into(),
        TagMark {
            category: vec![root, child],
            shot: vec![],
            ..TagMark::default()
        },
    );
    store
        .display_labels
        .insert("one.mov".into(), "My bird".into());
    store.save_sqlite_refresh(&fixture.database()).unwrap();
    let media_id = store.media_records[Path::new("one.mov")].id;
    let mut loaded = TagStore::load_sqlite(&fixture.database()).unwrap();
    let before = loaded.rules_revision();
    assert_eq!(loaded.merge_duplicate_rules().unwrap(), 2);
    assert_ne!(before, loaded.rules_revision());
    assert_eq!(
        loaded.marks[Path::new("one.mov")].category,
        vec![root, child, 52]
    );
    assert_eq!(
        loaded
            .rules
            .iter()
            .find(|rule| rule.id == 52)
            .unwrap()
            .parent,
        Some(child)
    );
    assert_eq!(loaded.merge_duplicate_rules().unwrap(), 0);
    loaded.save_sqlite_refresh(&fixture.database()).unwrap();
    let loaded = TagStore::load_sqlite(&fixture.database()).unwrap();
    assert_eq!(loaded.media_records[Path::new("one.mov")].id, media_id);
    assert_eq!(loaded.display_label(Path::new("one.mov")), Some("My bird"));
    assert_eq!(
        loaded.marks[Path::new("two.mov")].category,
        vec![root, child]
    );
}

#[test]
fn preset_rules_remap_ids_by_hierarchy_and_reject_conflicts_atomically() {
    let rule = |id, parent, name: &str, shortcut: Option<&str>| TagRule {
        id,
        parent,
        name: name.into(),
        tree: TagTree::Category,
        shortcut: shortcut.map(String::from),
        order: 0,
        ignore_short_media: None,
    };
    let mut store = TagStore::default();
    let existing = store.upsert(rule(0, None, "Existing", Some("A"))).unwrap();
    let root = store.upsert(rule(0, None, "Nature", Some("B"))).unwrap();
    let rules = vec![
        rule(99, Some(1), "Birds", Some("C")),
        rule(1, None, "nature", None),
    ];
    assert_eq!(store.import_rules(&rules).unwrap(), 1);
    assert_eq!(
        store
            .rules
            .iter()
            .find(|rule| rule.name == "Birds")
            .unwrap()
            .parent,
        Some(root)
    );
    assert_eq!(store.shortcut_target("A"), Some(existing));
    assert_eq!(store.shortcut_target("B"), None);
    assert_eq!(store.import_rules(&rules).unwrap(), 0);
    let before = store.rules.clone();
    for invalid in [
        vec![rule(1, None, "New", Some("A"))],
        vec![rule(1, None, "Reserved", Some("Ctrl+I"))],
        vec![rule(1, None, "Reserved", Some("Cmd+O"))],
        vec![
            rule(1, Some(2), "Cycle", None),
            rule(2, Some(1), "Cycle2", None),
        ],
        vec![
            rule(1, None, "Duplicate", None),
            rule(2, None, " duplicate ", None),
        ],
        vec![
            rule(1, None, "Valid", None),
            rule(2, Some(88), "Orphan", None),
        ],
    ] {
        assert!(store.import_rules(&invalid).is_err());
        assert_eq!(store.rules, before);
    }
    let birds = store
        .rules
        .iter()
        .find(|rule| rule.name == "Birds")
        .unwrap()
        .id;
    let swapped = vec![
        rule(1, None, "Existing", Some("C")),
        rule(2, None, "Nature", Some("B")),
        rule(3, Some(2), "Birds", Some("A")),
    ];
    store.import_rules(&swapped).unwrap();
    assert_eq!(store.shortcut_target("C"), Some(existing));
    assert_eq!(store.shortcut_target("A"), Some(birds));
    assert_eq!(store.shortcut_target("B"), Some(root));
}
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "folder-schema-{}-{unique}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn database(&self) -> PathBuf {
        self.0.join("project.sqlite3")
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn legacy(path: &Path) {
    with_database(path,|db|execute(db,"CREATE TABLE tag_rules(id INTEGER PRIMARY KEY,tree TEXT NOT NULL,parent_id INTEGER,name TEXT NOT NULL,shortcut TEXT,sort_order INTEGER NOT NULL,ignore_short_media INTEGER);
    CREATE TABLE media_marks(relative_path TEXT PRIMARY KEY,category_path TEXT NOT NULL,shot_path TEXT NOT NULL);
    CREATE TABLE media_origins(relative_path TEXT PRIMARY KEY,original_stem TEXT NOT NULL);
    CREATE TABLE manual_dates(relative_path TEXT PRIMARY KEY,date TEXT NOT NULL);
    CREATE TABLE media_labels(relative_path TEXT PRIMARY KEY,display_label TEXT NOT NULL);
    CREATE TABLE directory_operations(id INTEGER PRIMARY KEY AUTOINCREMENT,old_path TEXT NOT NULL,new_path TEXT NOT NULL,status TEXT NOT NULL,error TEXT,updated_at TEXT NOT NULL);
    INSERT INTO tag_rules VALUES(1,'C',NULL,'类别','A',0,NULL),(2,'C',1,'特写','B',0,NULL),(3,'S',NULL,'镜头','C',0,NULL);
    INSERT INTO media_marks VALUES('clips/one.mov','1,2','3'),('untagged.mov','','');
    INSERT INTO media_labels VALUES('clips/one.mov','采访 — 显示名称.mov');
    INSERT INTO media_origins VALUES('clips/one.mov','original');
    INSERT INTO manual_dates VALUES('clips/one.mov','20261014');
    INSERT INTO directory_operations VALUES(7,'old.mov','clips/one.mov','moved',NULL,'2026-10-14 12:00:00');
    PRAGMA user_version=0;")).unwrap();
}
fn rows(path: &Path, sql: &str) -> Vec<Vec<Option<String>>> {
    with_database_mode(path, false, |db| query(db, sql)).unwrap()
}
fn fingerprint(id: Option<i64>) -> MediaRecord {
    MediaRecord {
        id,
        size_bytes: Some(12),
        first_chunk_sha256: Some("a".repeat(64)),
        hashed_bytes: Some(12),
    }
}

#[test]
fn migration_normalizes_selected_endpoints_and_preserves_history() {
    let fixture = Fixture::new();
    let path = fixture.database();
    legacy(&path);
    let readonly = TagStore::load_sqlite_readonly(&path).unwrap();
    let before = fs::read(&path).unwrap();
    assert_eq!(
        readonly.display_label(Path::new("clips/one.mov")),
        Some("采访 — 显示名称.mov")
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    let store = TagStore::load_sqlite(&path).unwrap();
    assert_eq!(store.marks[Path::new("clips/one.mov")].category, vec![1, 2]);
    assert_eq!(store.marks[Path::new("clips/one.mov")].shot, vec![3]);
    assert_eq!(store.media_records.len(), 2);
    assert_eq!(store.display_labels, readonly.display_labels);
    assert_eq!(store.original_names, readonly.original_names);
    assert_eq!(store.manual_dates, readonly.manual_dates);
    assert_eq!(
        rows(&path, "PRAGMA user_version")[0][0].as_deref(),
        Some("2")
    );
    assert_eq!(
        rows(
            &path,
            "SELECT tag_id FROM media_tag_assignments ORDER BY tag_id"
        ),
        vec![vec![Some("2".into())], vec![Some("3".into())]]
    );
    assert!(
        rows(
            &path,
            "SELECT name FROM sqlite_master WHERE name='media_marks'"
        )
        .is_empty()
    );
    assert!(
        !rows(&path, "PRAGMA table_info(tag_rules)")
            .iter()
            .any(|r| r[1].as_deref() == Some("tree"))
    );
    assert_eq!(
        rows(
            &path,
            "SELECT id,old_path,new_path,status,updated_at FROM directory_operations"
        ),
        vec![vec![
            Some("7".into()),
            Some("old.mov".into()),
            Some("clips/one.mov".into()),
            Some("moved".into()),
            Some("2026-10-14 12:00:00".into())
        ]]
    );
    assert!(rows(&path, "PRAGMA foreign_key_check").is_empty());
}

#[test]
fn stable_media_ids_follow_moves_and_explicit_forget_nulls_history() {
    let fixture = Fixture::new();
    let path = fixture.database();
    let mut store = TagStore::default();
    store
        .media_records
        .insert("old.mov".into(), fingerprint(None));
    store
        .display_labels
        .insert("old.mov".into(), "标签.mov".into());
    store.save_sqlite_refresh(&path).unwrap();
    let id = store.media_records[Path::new("old.mov")].id.unwrap();
    let log = TagStore::log_directory_operation(
        &path,
        Path::new("old.mov"),
        Path::new("new.mov"),
        "planned",
        None,
    )
    .unwrap();
    store.relocate_media_record(Path::new("old.mov"), "new.mov".into());
    store.save_sqlite_refresh(&path).unwrap();
    assert_eq!(store.media_records[Path::new("new.mov")].id, Some(id));
    assert_eq!(store.display_label(Path::new("new.mov")), Some("标签.mov"));
    assert_eq!(
        rows(
            &path,
            &format!("SELECT media_id,old_path FROM directory_operations WHERE id={log}")
        )[0],
        vec![Some(id.to_string()), Some("old.mov".into())]
    );
    store.forget_media(Path::new("new.mov"));
    store.save_sqlite_refresh(&path).unwrap();
    assert!(store.media_records.is_empty());
    assert!(store.display_labels.is_empty());
    assert_eq!(
        rows(
            &path,
            &format!("SELECT media_id,old_path FROM directory_operations WHERE id={log}")
        )[0],
        vec![None, Some("old.mov".into())]
    );
}

#[test]
fn imported_database_ids_are_remapped_by_path() {
    let source = Fixture::new();
    let target = Fixture::new();
    let mut left = TagStore::default();
    left.media_records
        .insert("source.mov".into(), fingerprint(None));
    left.display_labels
        .insert("source.mov".into(), "imported".into());
    left.save_sqlite_refresh(&source.database()).unwrap();
    let mut right = TagStore::default();
    right
        .media_records
        .insert("target.mov".into(), MediaRecord::default());
    right.save_sqlite_refresh(&target.database()).unwrap();
    let target_id = right.media_records[Path::new("target.mov")].id;
    let mut imported = TagStore::load_sqlite_readonly(&source.database()).unwrap();
    assert_eq!(
        imported.media_records[Path::new("source.mov")].id,
        target_id
    );
    imported.save_sqlite_refresh(&target.database()).unwrap();
    assert_eq!(
        imported.media_records[Path::new("target.mov")].id,
        target_id
    );
    assert_ne!(
        imported.media_records[Path::new("source.mov")].id,
        target_id
    );
    assert_eq!(
        imported.display_label(Path::new("source.mov")),
        Some("imported")
    );
}

#[test]
fn foreign_keys_and_semantic_validation_reject_invalid_relationships() {
    let fixture = Fixture::new();
    let path = fixture.database();
    legacy(&path);
    TagStore::load_sqlite(&path).unwrap();
    with_database(&path,|db| {
        assert_eq!(query(db,"PRAGMA foreign_keys")?[0][0].as_deref(),Some("1"));
        assert!(execute(db,"INSERT INTO media_labels(media_id,display_label) VALUES(999,'orphan')").is_err());
        assert!(execute(db,"INSERT INTO tag_tree_roots(tag_id,tree_code) VALUES(2,'invalid')").is_err());
        execute(db,"INSERT INTO media_tag_assignments(media_id,tag_id) SELECT media_id,1 FROM media_tag_assignments WHERE tag_id=2")
    }).unwrap();
    assert!(
        TagStore::load_sqlite_readonly(&path)
            .unwrap_err()
            .contains("多个")
    );
}

#[test]
fn invalid_legacy_and_failed_save_leave_legacy_schema_unchanged() {
    let fixture = Fixture::new();
    let path = fixture.database();
    legacy(&path);
    let mut store = TagStore::load_sqlite_readonly(&path).unwrap();
    store.rules[0].name = "invalid\0name".into();
    assert!(store.save_sqlite(&path).is_err());
    assert_eq!(
        rows(&path, "PRAGMA user_version")[0][0].as_deref(),
        Some("0")
    );
    assert!(
        !rows(
            &path,
            "SELECT name FROM sqlite_master WHERE name='media_marks'"
        )
        .is_empty()
    );
    assert!(rows(&path, "SELECT name FROM sqlite_master WHERE name='media'").is_empty());
    with_database(&path, |db| {
        execute(
            db,
            "UPDATE media_marks SET category_path='999' WHERE relative_path='clips/one.mov'",
        )
    })
    .unwrap();
    let before = fs::read(&path).unwrap();
    assert!(TagStore::load_sqlite(&path).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn future_schema_is_rejected_without_mutation() {
    let fixture = Fixture::new();
    let path = fixture.database();
    legacy(&path);
    with_database(&path, |db| execute(db, "PRAGMA user_version=99")).unwrap();
    let before = fs::read(&path).unwrap();
    assert!(TagStore::load_sqlite(&path).is_err());
    assert!(TagStore::load_sqlite_readonly(&path).is_err());
    assert!(TagStore::default().save_sqlite(&path).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn fingerprints_allow_duplicates_and_roundtrip_without_full_file_hashing() {
    let fixture = Fixture::new();
    let mut store = TagStore::default();
    store
        .media_records
        .insert("one.mov".into(), fingerprint(None));
    store
        .media_records
        .insert("copy.mov".into(), fingerprint(None));
    store.save_sqlite_refresh(&fixture.database()).unwrap();
    assert_eq!(store.media_records.len(), 2);
    assert_eq!(
        store.media_records[Path::new("one.mov")].first_chunk_sha256,
        Some("a".repeat(64))
    );
    assert_ne!(
        store.media_records[Path::new("one.mov")].id,
        store.media_records[Path::new("copy.mov")].id
    );
    assert_eq!(
        store.media_records[Path::new("one.mov")].hashed_bytes,
        Some(12)
    );
    assert!(
        !rows(&fixture.database(), "PRAGMA table_info(media)")
            .iter()
            .any(|row| row[1].as_deref() == Some("hashed_bytes"))
    );
    store
        .media_records
        .get_mut(Path::new("one.mov"))
        .unwrap()
        .hashed_bytes = Some(13);
    assert!(store.save_sqlite(&fixture.database()).is_err());
}

#[test]
fn normalized_readonly_import_does_not_change_database_bytes() {
    let fixture = Fixture::new();
    let path = fixture.database();
    legacy(&path);
    let expected = TagStore::load_sqlite(&path).unwrap();
    let before = fs::read(&path).unwrap();
    let actual = TagStore::load_sqlite_readonly(&path).unwrap();
    assert_eq!(actual.media_records, expected.media_records);
    assert_eq!(actual.marks, expected.marks);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn unrelated_database_is_not_treated_as_empty_import() {
    let fixture = Fixture::new();
    let path = fixture.database();
    with_database(&path, |db| {
        execute(db, "CREATE TABLE unrelated(value TEXT)")
    })
    .unwrap();
    let before = fs::read(&path).unwrap();
    assert!(TagStore::load_sqlite_readonly(&path).is_err());
    assert!(TagStore::load_sqlite(&path).is_err());
    assert!(TagStore::default().save_sqlite(&path).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn stable_ids_survive_swapped_paths_and_unknown_fingerprints() {
    let fixture = Fixture::new();
    let path = fixture.database();
    let mut store = TagStore::default();
    store
        .media_records
        .insert("one.mov".into(), fingerprint(None));
    store
        .media_records
        .insert("two.mov".into(), fingerprint(None));
    store.save_sqlite_refresh(&path).unwrap();
    let first = store.media_records[Path::new("one.mov")].id;
    let second = store.media_records[Path::new("two.mov")].id;
    store.relocate_media_record(Path::new("one.mov"), "temporary.mov".into());
    store.relocate_media_record(Path::new("two.mov"), "one.mov".into());
    store.relocate_media_record(Path::new("temporary.mov"), "two.mov".into());
    let record = store.media_records.get_mut(Path::new("two.mov")).unwrap();
    record.size_bytes = None;
    record.first_chunk_sha256 = None;
    record.hashed_bytes = None;
    store.save_sqlite_refresh(&path).unwrap();
    assert_eq!(store.media_records[Path::new("one.mov")].id, second);
    assert_eq!(store.media_records[Path::new("two.mov")].id, first);
    assert_eq!(
        store.media_records[Path::new("two.mov")].first_chunk_sha256,
        Some("a".repeat(64))
    );
}

#[test]
fn semantic_validation_rejects_missing_root_ownership_and_cycles() {
    let fixture = Fixture::new();
    let path = fixture.database();
    legacy(&path);
    TagStore::load_sqlite(&path).unwrap();
    with_database(&path, |db| {
        execute(db, "DELETE FROM tag_tree_roots WHERE tag_id=1")
    })
    .unwrap();
    assert!(
        TagStore::load_sqlite_readonly(&path)
            .unwrap_err()
            .contains("归属")
    );
    with_database(&path, |db| {
        execute(db, "UPDATE tag_rules SET parent_id=2 WHERE id=1")
    })
    .unwrap();
    assert!(
        TagStore::load_sqlite_readonly(&path)
            .unwrap_err()
            .contains("循环")
    );
}

#[test]
fn parent_insert_order_does_not_change_tree_membership() {
    let fixture = Fixture::new();
    let mut store = TagStore {
        rules: vec![
            TagRule {
                id: 1,
                tree: TagTree::Category,
                parent: Some(9),
                name: "child".into(),
                shortcut: None,
                order: 0,
                ignore_short_media: None,
            },
            TagRule {
                id: 9,
                tree: TagTree::Category,
                parent: None,
                name: "root".into(),
                shortcut: None,
                order: 0,
                ignore_short_media: None,
            },
        ],
        ..Default::default()
    };
    store.marks.insert(
        "clip.mov".into(),
        TagMark {
            category: vec![9, 1],
            shot: vec![],
            ..TagMark::default()
        },
    );
    store.save_sqlite_refresh(&fixture.database()).unwrap();
    assert_eq!(store.marks[Path::new("clip.mov")].category, vec![9, 1]);
}
