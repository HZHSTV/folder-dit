//! Local, bounded source-file fingerprints and conservative path reconciliation.
//!
//! A prefix hash is a relocation hint, not proof that two complete files match.
//! Only an unambiguous match across both inventories may move an existing record.

use crate::MediaItem;
use crate::tagging::{MediaRecord, TagStore};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, Metadata};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

pub const FIRST_CHUNK_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MediaFingerprint {
    pub size_bytes: u64,
    pub hashed_bytes: u64,
    pub first_chunk_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScannedMediaIdentity {
    pub relative_path: PathBuf,
    /// Size observed by the media scanner, also available when hashing fails.
    pub size_bytes: u64,
    pub fingerprint: Result<MediaFingerprint, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IdentityReport {
    pub added: usize,
    pub relocated: usize,
    pub fingerprinted: usize,
    pub identity_changes: usize,
    pub ambiguous: usize,
    pub hash_errors: usize,
    pub missing: usize,
    pub changed: bool,
    pub messages: Vec<String>,
    pub relocations: Vec<(PathBuf, PathBuf)>,
}

/// Reads at most the first MiB of each original file. Call from a scan worker,
/// never from the GUI update path. Errors are retained per file, not propagated
/// as an incomplete inventory that could make present files appear missing.
pub fn scan_media_identities(items: &[MediaItem]) -> Vec<ScannedMediaIdentity> {
    items
        .iter()
        .map(|item| ScannedMediaIdentity {
            relative_path: item.relative_path.clone(),
            size_bytes: item.size,
            fingerprint: fingerprint_item(item),
        })
        .collect()
}

fn fingerprint_item(item: &MediaItem) -> Result<MediaFingerprint, String> {
    let mut file = File::open(&item.absolute_path).map_err(|error| error.to_string())?;
    let before = file.metadata().map_err(|error| error.to_string())?;
    if !before.is_file() {
        return Err("素材不是普通文件".into());
    }
    if before.len() != item.size
        || item
            .modified
            .zip(before.modified().ok())
            .is_some_and(|(scanned, current)| scanned != current)
    {
        return Err("文件在扫描后发生变化，请重新扫描".into());
    }
    let hashed_bytes = before.len().min(FIRST_CHUNK_BYTES);
    let mut remaining = hashed_bytes;
    let mut buffer = [0_u8; 64 * 1024];
    let mut hasher = Sha256::new();
    while remaining > 0 {
        let count = remaining.min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..count])
            .map_err(|error| format!("读取素材首段失败：{error}"))?;
        hasher.update(&buffer[..count]);
        remaining -= count as u64;
    }
    let after = file.metadata().map_err(|error| error.to_string())?;
    let current_path = fs::metadata(&item.absolute_path).map_err(|error| error.to_string())?;
    if !same_snapshot(&before, &after) || !same_snapshot(&after, &current_path) {
        return Err("文件在计算指纹时发生变化，请重新扫描".into());
    }
    Ok(MediaFingerprint {
        size_bytes: before.len(),
        hashed_bytes,
        first_chunk_sha256: hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    })
}

pub(crate) fn same_snapshot(left: &Metadata, right: &Metadata) -> bool {
    if left.len() != right.len() || left.modified().ok() != right.modified().ok() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if left.dev() != right.dev() || left.ino() != right.ino() {
            return false;
        }
    }
    right.is_file()
}

impl MediaFingerprint {
    fn from_record(record: &MediaRecord) -> Option<Self> {
        Some(Self {
            size_bytes: record.size_bytes?,
            hashed_bytes: record.hashed_bytes?,
            first_chunk_sha256: record.first_chunk_sha256.clone()?,
        })
    }

    fn as_record(&self) -> MediaRecord {
        MediaRecord {
            id: None,
            size_bytes: Some(self.size_bytes),
            first_chunk_sha256: Some(self.first_chunk_sha256.clone()),
            hashed_bytes: Some(self.hashed_bytes),
        }
    }

    fn valid(&self) -> bool {
        self.size_bytes <= i64::MAX as u64
            && self.hashed_bytes == self.size_bytes.min(FIRST_CHUNK_BYTES)
            && self.first_chunk_sha256.len() == 64
            && self
                .first_chunk_sha256
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    }
}

fn valid_relative_path(path: &Path) -> bool {
    path.to_str()
        .is_some_and(|text| !text.is_empty() && !text.contains('\0'))
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

/// Reconciles one complete project scan with existing records, without saving.
/// The caller can persist this candidate store transactionally before displaying
/// it. Missing records and same-path replacements keep their original metadata.
pub fn reconcile_media_identities(
    store: &mut TagStore,
    inventory: &[ScannedMediaIdentity],
) -> IdentityReport {
    let mut report = IdentityReport::default();
    let mut current = BTreeMap::new();
    let mut duplicate_paths = HashSet::new();
    for identity in inventory {
        if !valid_relative_path(&identity.relative_path) {
            report.hash_errors += 1;
            report.messages.push(format!(
                "无效的素材相对路径：{}",
                identity.relative_path.display()
            ));
            continue;
        }
        if current
            .insert(identity.relative_path.clone(), identity)
            .is_some()
        {
            duplicate_paths.insert(identity.relative_path.clone());
        }
    }
    let present: HashSet<_> = current.keys().cloned().collect();
    let known: HashSet<_> = store
        .media_records
        .keys()
        .chain(store.marks.keys())
        .chain(store.display_labels.keys())
        .chain(store.original_names.keys())
        .chain(store.manual_dates.keys())
        .cloned()
        .collect();
    let mut old_by_fingerprint: HashMap<MediaFingerprint, Vec<PathBuf>> = HashMap::new();
    for (path, record) in &store.media_records {
        if let Some(fingerprint) =
            MediaFingerprint::from_record(record).filter(MediaFingerprint::valid)
        {
            old_by_fingerprint
                .entry(fingerprint)
                .or_default()
                .push(path.clone());
        }
    }
    let mut current_by_fingerprint: HashMap<MediaFingerprint, Vec<PathBuf>> = HashMap::new();
    let mut uncertain_sizes = HashSet::new();
    for (path, identity) in &current {
        match &identity.fingerprint {
            Ok(fingerprint) if fingerprint.valid() && !duplicate_paths.contains(path) => {
                current_by_fingerprint
                    .entry(fingerprint.clone())
                    .or_default()
                    .push(path.clone());
            }
            _ => {
                uncertain_sizes.insert(identity.size_bytes);
            }
        }
    }

    for (path, identity) in current {
        let fingerprint = match &identity.fingerprint {
            Ok(fingerprint) if fingerprint.valid() && !duplicate_paths.contains(&path) => {
                fingerprint
            }
            result => {
                report.hash_errors += 1;
                let reason = if duplicate_paths.contains(&path) {
                    "扫描中出现重复路径".to_string()
                } else {
                    result
                        .as_ref()
                        .err()
                        .cloned()
                        .unwrap_or_else(|| "素材指纹格式无效".into())
                };
                report
                    .messages
                    .push(format!("{}：{reason}；保留已有素材记录", path.display()));
                if let std::collections::hash_map::Entry::Vacant(entry) =
                    store.media_records.entry(path)
                {
                    entry.insert(MediaRecord::default());
                    report.added += 1;
                    report.changed = true;
                }
                continue;
            }
        };

        // A prior failed hash may already have persisted an otherwise empty
        // placeholder at this destination. It is still eligible for a retry;
        // actual user metadata or any established fingerprint blocks merging.
        let empty_placeholder = store.media_records.get(&path).is_some_and(|record| {
            record.size_bytes.is_none()
                && record.hashed_bytes.is_none()
                && record.first_chunk_sha256.is_none()
                && !store.display_labels.contains_key(&path)
                && !store.original_names.contains_key(&path)
                && !store.manual_dates.contains_key(&path)
                && store
                    .marks
                    .get(&path)
                    .is_none_or(|mark| mark.paths().iter().all(|(_, path)| path.is_empty()))
        });
        if (!known.contains(&path) || empty_placeholder)
            && let Some(candidates) = old_by_fingerprint.get(fingerprint)
        {
            let missing_candidates: Vec<_> = candidates
                .iter()
                .filter(|old| !present.contains(*old))
                .collect();
            if !missing_candidates.is_empty() {
                let unique_current = current_by_fingerprint
                    .get(fingerprint)
                    .is_some_and(|paths| paths.len() == 1);
                if candidates.len() == 1
                    && unique_current
                    && !uncertain_sizes.contains(&fingerprint.size_bytes)
                {
                    let old = missing_candidates[0];
                    if empty_placeholder {
                        // Retire the placeholder ID before the durable old
                        // ID takes its path in the same save transaction.
                        store.forget_media(&path);
                    }
                    store.relocate_media_record(old, path.clone());
                    report.relocated += 1;
                    report.changed = true;
                    report.relocations.push((old.clone(), path.clone()));
                    report.messages.push(format!(
                        "已关联移动素材：{} → {}",
                        old.display(),
                        path.display()
                    ));
                } else {
                    report.ambiguous += 1;
                    report.messages.push(format!(
                        "{}：首段指纹存在多个或无法确认的匹配，未转移标签",
                        path.display()
                    ));
                }
            }
        }

        match store.media_records.get_mut(&path) {
            Some(record) => {
                let has_identity = record.size_bytes.is_some()
                    || record.hashed_bytes.is_some()
                    || record.first_chunk_sha256.is_some();
                if has_identity
                    && MediaFingerprint::from_record(record).as_ref() != Some(fingerprint)
                {
                    report.identity_changes += 1;
                    report.messages.push(format!(
                        "{}：文件身份已变化，保留原指纹和标签，未自动重新关联",
                        path.display()
                    ));
                } else if !has_identity {
                    let id = record.id;
                    *record = fingerprint.as_record();
                    record.id = id;
                    report.fingerprinted += 1;
                    report.changed = true;
                }
            }
            None => {
                store.media_records.insert(path, fingerprint.as_record());
                report.added += 1;
                report.changed = true;
            }
        }
    }
    report.missing = store
        .media_records
        .keys()
        .filter(|path| !present.contains(*path))
        .count();
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tagging::TagMark;
    use crate::{MediaStatus, MediaType};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "folder-media-identity-{}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed),
            ));
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }

        fn file(&self, relative: &str, contents: &[u8]) -> MediaItem {
            let absolute_path = self.0.join(relative);
            fs::create_dir_all(absolute_path.parent().unwrap()).unwrap();
            fs::write(&absolute_path, contents).unwrap();
            self.item(relative)
        }

        fn item(&self, relative: &str) -> MediaItem {
            let absolute_path = self.0.join(relative);
            let metadata = fs::metadata(&absolute_path).unwrap();
            MediaItem {
                relative_path: relative.into(),
                absolute_path,
                media_type: MediaType::Video,
                status: MediaStatus::Ready,
                size: metadata.len(),
                modified: metadata.modified().ok(),
                metadata: None,
                probe_error: None,
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn tracked(item: &MediaItem) -> TagStore {
        let mut store = TagStore::default();
        reconcile_media_identities(
            &mut store,
            &scan_media_identities(std::slice::from_ref(item)),
        );
        store.media_records.get_mut(&item.relative_path).unwrap().id = Some(41);
        store
            .display_labels
            .insert(item.relative_path.clone(), "海边镜头".into());
        store
            .original_names
            .insert(item.relative_path.clone(), "camera-original".into());
        store
            .manual_dates
            .insert(item.relative_path.clone(), "20261014".into());
        store.marks.insert(
            item.relative_path.clone(),
            TagMark {
                category: vec![1, 2],
                shot: vec![3],
                ..TagMark::default()
            },
        );
        store
    }

    #[test]
    fn hashes_exact_prefix_and_handles_short_and_empty_files() {
        let fixture = Fixture::new();
        let small = fixture.file("small.mov", b"abc");
        let empty = fixture.file("empty.mov", b"");
        let mut first = vec![b'x'; FIRST_CHUNK_BYTES as usize];
        first.extend_from_slice(b"tail-one");
        let mut second = first.clone();
        *second.last_mut().unwrap() = b'!';
        let first = fixture.file("first.mov", &first);
        let second = fixture.file("second.mov", &second);
        let inventory = scan_media_identities(&[small, empty, first, second]);
        let small = inventory[0].fingerprint.as_ref().unwrap();
        assert_eq!(small.hashed_bytes, 3);
        assert_eq!(
            small.first_chunk_sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let empty = inventory[1].fingerprint.as_ref().unwrap();
        assert_eq!(empty.hashed_bytes, 0);
        assert_eq!(
            empty.first_chunk_sha256,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(inventory[2].fingerprint, inventory[3].fingerprint);
        assert_eq!(
            inventory[2].fingerprint.as_ref().unwrap().hashed_bytes,
            FIRST_CHUNK_BYTES
        );
    }

    #[test]
    fn unique_external_move_preserves_id_and_all_metadata() {
        let fixture = Fixture::new();
        let item = fixture.file("old.mov", b"unique content");
        let mut store = tracked(&item);
        let original = store.media_records[Path::new("old.mov")].clone();
        fs::create_dir_all(fixture.0.join("nested")).unwrap();
        fs::rename(&item.absolute_path, fixture.0.join("nested/new.mov")).unwrap();
        let inventory = scan_media_identities(&[fixture.item("nested/new.mov")]);
        let report = reconcile_media_identities(&mut store, &inventory);
        let new = Path::new("nested/new.mov");
        assert_eq!(report.relocated, 1);
        assert_eq!(report.missing, 0);
        assert!(report.changed);
        assert_eq!(store.media_records[new], original);
        assert!(!store.media_records.contains_key(Path::new("old.mov")));
        assert_eq!(store.display_label(new), Some("海边镜头"));
        assert_eq!(store.original_names[new], "camera-original");
        assert_eq!(store.manual_dates[new], "20261014");
        assert_eq!(store.marks[new].category, vec![1, 2]);
        assert!(!reconcile_media_identities(&mut store, &inventory).changed);
    }

    #[test]
    fn ambiguous_prefixes_and_still_present_copies_do_not_receive_old_labels() {
        for keep_original in [false, true] {
            let fixture = Fixture::new();
            let item = fixture.file("original.mov", b"same prefix and size");
            let mut store = tracked(&item);
            let mut items = vec![fixture.file("copy.mov", b"same prefix and size")];
            if keep_original {
                items.push(item.clone());
            } else {
                fs::remove_file(&item.absolute_path).unwrap();
                items.push(fixture.file("another.mov", b"same prefix and size"));
            }
            let report = reconcile_media_identities(&mut store, &scan_media_identities(&items));
            assert_eq!(report.relocated, 0);
            assert_eq!(
                store.display_label(Path::new("original.mov")),
                Some("海边镜头")
            );
            assert!(store.display_label(Path::new("copy.mov")).is_none());
            if !keep_original {
                assert_eq!(report.ambiguous, 2);
            }
        }
    }

    #[test]
    fn duplicate_old_records_and_existing_destination_metadata_block_relocation() {
        let fixture = Fixture::new();
        let old = fixture.file("old.mov", b"identical");
        let mut store = tracked(&old);
        let record = store.media_records[&old.relative_path].clone();
        store.media_records.insert(
            "other-old.mov".into(),
            MediaRecord {
                id: Some(42),
                ..record
            },
        );
        let new = fixture.file("new.mov", b"identical");
        let inventory = scan_media_identities(&[new]);
        let report = reconcile_media_identities(&mut store, &inventory);
        assert_eq!(report.ambiguous, 1);
        assert_eq!(report.relocated, 0);
        assert_eq!(report.missing, 2);
        let mut store = tracked(&old);
        store
            .display_labels
            .insert("new.mov".into(), "existing destination label".into());
        let report = reconcile_media_identities(&mut store, &inventory);
        assert_eq!(report.relocated, 0);
        assert_eq!(
            store.display_label(Path::new("new.mov")),
            Some("existing destination label")
        );
        assert_eq!(store.display_label(Path::new("old.mov")), Some("海边镜头"));
    }

    #[test]
    fn same_path_replacement_preserves_original_identity_and_metadata() {
        let fixture = Fixture::new();
        let item = fixture.file("clip.mov", b"first content");
        let mut store = tracked(&item);
        let original = store.media_records.clone();
        let replacement = fixture.file("clip.mov", b"other content");
        let report = reconcile_media_identities(&mut store, &scan_media_identities(&[replacement]));
        assert_eq!(report.identity_changes, 1);
        assert!(!report.changed);
        assert_eq!(store.media_records, original);
        assert_eq!(store.display_label(Path::new("clip.mov")), Some("海边镜头"));
    }

    #[test]
    fn hash_failures_preserve_records_and_unknown_files_can_be_retried() {
        let fixture = Fixture::new();
        let item = fixture.file("known.mov", b"known");
        let mut store = tracked(&item);
        let original = store.media_records.clone();
        let missing = fixture.file("new.mov", b"new");
        fs::remove_file(&item.absolute_path).unwrap();
        fs::remove_file(&missing.absolute_path).unwrap();
        let inventory = scan_media_identities(&[item, missing]);
        assert!(inventory.iter().all(|entry| entry.fingerprint.is_err()));
        let report = reconcile_media_identities(&mut store, &inventory);
        assert_eq!(report.hash_errors, 2);
        assert_eq!(
            store.media_records[Path::new("known.mov")],
            original[Path::new("known.mov")]
        );
        assert_eq!(
            store.media_records[Path::new("new.mov")],
            MediaRecord::default()
        );
        store
            .media_records
            .get_mut(Path::new("new.mov"))
            .unwrap()
            .id = Some(55);
        let recovered = fixture.file("new.mov", b"new");
        let report = reconcile_media_identities(&mut store, &scan_media_identities(&[recovered]));
        assert_eq!(report.fingerprinted, 1);
        assert_eq!(report.missing, 1);
        assert_eq!(store.media_records[Path::new("new.mov")].id, Some(55));
    }

    #[test]
    fn failed_first_hash_can_relocate_on_retry_after_placeholder_was_saved() {
        let fixture = Fixture::new();
        let old = fixture.file("old.mov", b"original content");
        let database = fixture.0.join("metadata.sqlite3");
        let mut store = TagStore::default();
        reconcile_media_identities(
            &mut store,
            &scan_media_identities(std::slice::from_ref(&old)),
        );
        store
            .display_labels
            .insert(old.relative_path.clone(), "原素材标签".into());
        store.save_sqlite_refresh(&database).unwrap();
        let original_id = store.media_records[Path::new("old.mov")].id;
        fs::rename(&old.absolute_path, fixture.0.join("new.mov")).unwrap();
        let first_scan = ScannedMediaIdentity {
            relative_path: "new.mov".into(),
            size_bytes: old.size,
            fingerprint: Err("temporary read failure".into()),
        };
        reconcile_media_identities(&mut store, &[first_scan]);
        store.save_sqlite_refresh(&database).unwrap();
        assert_ne!(store.media_records[Path::new("new.mov")].id, original_id);
        // Retry after a reload as well: the provisional ID must be retired in
        // SQLite before the original ID moves into its unique relative_path.
        store = TagStore::load_sqlite(&database).unwrap();
        let retry = scan_media_identities(&[fixture.item("new.mov")]);
        let report = reconcile_media_identities(&mut store, &retry);
        assert_eq!(report.relocated, 1);
        store.save_sqlite_refresh(&database).unwrap();
        assert_eq!(store.media_records.len(), 1);
        assert_eq!(store.media_records[Path::new("new.mov")].id, original_id);
        assert_eq!(
            store.display_label(Path::new("new.mov")),
            Some("原素材标签")
        );
        assert!(!store.media_records.contains_key(Path::new("old.mov")));
    }

    #[test]
    fn provisional_destination_with_user_metadata_is_never_merged_on_retry() {
        let fixture = Fixture::new();
        let old = fixture.file("old.mov", b"same file");
        let new = fixture.file("new.mov", b"same file");
        for custom_dimension_only in [false, true] {
            let mut store = tracked(&old);
            store
                .media_records
                .insert("new.mov".into(), MediaRecord::default());
            if custom_dimension_only {
                store.marks.insert(
                    "new.mov".into(),
                    TagMark {
                        dimensions: HashMap::from([(7, vec![42])]),
                        ..TagMark::default()
                    },
                );
            } else {
                store
                    .display_labels
                    .insert("new.mov".into(), "保留此标签".into());
            }
            let report = reconcile_media_identities(
                &mut store,
                &scan_media_identities(std::slice::from_ref(&new)),
            );
            assert_eq!(report.relocated, 0);
            if custom_dimension_only {
                assert_eq!(store.marks[Path::new("new.mov")].dimensions[&7], [42]);
            } else {
                assert_eq!(
                    store.display_label(Path::new("new.mov")),
                    Some("保留此标签")
                );
            }
            assert_eq!(store.display_label(Path::new("old.mov")), Some("海边镜头"));
            assert_eq!(report.fingerprinted, 1);
        }
    }

    #[test]
    fn unknown_same_size_file_blocks_otherwise_unique_relocation() {
        let fixture = Fixture::new();
        let old = fixture.file("old.mov", b"same");
        let mut store = tracked(&old);
        let new = fixture.file("new.mov", b"same");
        let unreadable = fixture.file("unreadable.mov", b"same");
        fs::remove_file(&unreadable.absolute_path).unwrap();
        let report =
            reconcile_media_identities(&mut store, &scan_media_identities(&[new, unreadable]));
        assert_eq!(report.ambiguous, 1);
        assert_eq!(report.relocated, 0);
        assert_eq!(store.display_label(Path::new("old.mov")), Some("海边镜头"));
    }

    #[test]
    fn scanner_rejects_stale_snapshot_and_invalid_paths_never_enter_store() {
        let fixture = Fixture::new();
        let item = fixture.file("stale.mov", b"short");
        fs::write(&item.absolute_path, b"longer replacement").unwrap();
        assert!(scan_media_identities(&[item])[0].fingerprint.is_err());
        let mut store = TagStore::default();
        let invalid = ScannedMediaIdentity {
            relative_path: "../outside.mov".into(),
            size_bytes: 1,
            fingerprint: Err("not read".into()),
        };
        let report = reconcile_media_identities(&mut store, &[invalid]);
        assert_eq!(report.hash_errors, 1);
        assert!(!report.changed);
        assert!(store.media_records.is_empty());
    }
}
