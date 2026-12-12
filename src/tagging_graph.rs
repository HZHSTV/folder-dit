//! Project metadata in an embedded LadybugDB property graph.
//! One shared handle owns the file lock; controllers serialize mutations through
//! optimistic revisions. Values are parameters, never interpolated Cypher.
use super::*;
use lbug::{Connection, Database, SystemConfig, Value};
use std::sync::{Arc, Mutex, OnceLock, Weak};

#[path = "tagging_graph/file_id.rs"]
mod file_id;
#[path = "tagging_graph/upgrade.rs"]
mod upgrade;

pub(super) struct GraphDatabase {
    database: Mutex<Database>,
    file_id: file_id::FileId,
    readonly: bool,
}

impl std::fmt::Debug for GraphDatabase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GraphDatabase")
            .field("readonly", &self.readonly)
            .finish_non_exhaustive()
    }
}

type Handles = HashMap<PathBuf, Weak<GraphDatabase>>;
static HANDLES: OnceLock<Mutex<Handles>> = OnceLock::new();
const VERSION: i64 = 1;

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MediaData {
    record: MediaRecord,
    original: Option<String>,
    date: Option<String>,
    label: Option<String>,
    marked: bool,
}

fn run(c: &Connection<'_>, cypher: &str, params: Vec<(&str, Value)>) -> Result<(), String> {
    let mut prepared = c.prepare(cypher).map_err(|e| e.to_string())?;
    c.execute(&mut prepared, params)
        .map_err(|e| e.to_string())?;
    Ok(())
}
fn rows(c: &Connection<'_>, cypher: &str) -> Result<Vec<Vec<Value>>, String> {
    c.query(cypher)
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())
}
fn text(v: &Value) -> Result<&str, String> {
    if let Value::String(s) = v {
        Ok(s)
    } else {
        Err("Invalid graph text".into())
    }
}
fn number(v: &Value) -> Result<i64, String> {
    if let Value::Int64(n) = v {
        Ok(*n)
    } else {
        Err("Invalid graph integer".into())
    }
}
fn json<T: serde::Serialize>(value: &T) -> Result<Value, String> {
    serde_json::to_string(value)
        .map(Value::String)
        .map_err(|e| e.to_string())
}
fn decode<T: serde::de::DeserializeOwned>(value: &Value) -> Result<T, String> {
    serde_json::from_str(text(value)?).map_err(|e| e.to_string())
}
fn transaction<T>(
    c: &Connection<'_>,
    operation: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    rows(c, "BEGIN TRANSACTION")?;
    let result = operation().and_then(|value| {
        rows(c, "COMMIT")?;
        Ok(value)
    });
    if result.is_err() {
        let _ = rows(c, "ROLLBACK");
    }
    result
}

fn open_database(path: &Path, readonly: bool) -> Result<Database, String> {
    Database::new(
        path,
        SystemConfig::default()
            .buffer_pool_size(64 * 1024 * 1024)
            .max_db_size(16 * 1024 * 1024 * 1024)
            .max_num_threads(2)
            .read_only(readonly)
            .throw_on_wal_replay_failure(true),
    )
    .map_err(|e| format!("Cannot open project graph: {e}"))
}

fn handles() -> Result<std::sync::MutexGuard<'static, Handles>, String> {
    HANDLES
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| "Graph handle lock failed".to_owned())
}

const REPLACED: &str = "Project database changed on disk. Close the project and reopen it.";

impl GraphDatabase {
    fn lock_for(&self, path: &Path) -> Result<std::sync::MutexGuard<'_, Database>, String> {
        let database = self.database.lock().map_err(|_| "Graph lock failed")?;
        // The path may have changed while waiting for another transaction.
        if file_id::at(&database_identity(path)?).map_err(|e| e.to_string())? != self.file_id {
            return Err(REPLACED.into());
        }
        Ok(database)
    }
}

// A name can be reused while the engine still holds the original file.
// Also reject a second name for a live file before probing its header.
fn registered(handles: &Handles, path: &Path) -> Result<Option<Arc<GraphDatabase>>, String> {
    if handles.is_empty() {
        return Ok(None);
    }
    let live = handles.get(path).and_then(Weak::upgrade);
    let current = match file_id::at(path) {
        Ok(id) => id,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && live.is_none() => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    if let Some(handle) = live {
        if handle.file_id != current {
            return Err(REPLACED.into());
        }
        return Ok(Some(handle));
    }
    if handles
        .values()
        .filter_map(Weak::upgrade)
        .any(|handle| handle.file_id == current)
    {
        return Err("Project database is already open under another path.".into());
    }
    Ok(None)
}

pub(super) fn is_legacy_sqlite(path: &Path) -> Result<bool, String> {
    use std::io::Read;
    // Closing any other descriptor for a locked file releases the process's
    // POSIX record lock. Serialize probes with upgrades and skip live graphs.
    let handles = handles()?;
    if registered(&handles, &database_identity(path)?)?.is_some() {
        return Ok(false);
    }
    let mut header = [0u8; 16];
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let size = file.read(&mut header).map_err(|e| e.to_string())?;
    Ok(size == 16 && &header == b"SQLite format 3\0")
}

fn open(path: &Path, readonly: bool, create: bool) -> Result<Arc<GraphDatabase>, String> {
    if !create && !path.is_file() {
        return Err("Project graph does not exist".into());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut handles = handles()?;
    let identity = database_identity(path)?;
    crate::project_storage::check_upgrade_recovery(path)?;
    handles.retain(|_, handle| handle.strong_count() > 0);
    if let Some(handle) = registered(&handles, &identity)? {
        if !readonly && handle.readonly {
            return Err("Project graph is open read-only".into());
        }
        return Ok(handle);
    }
    let new = !path.try_exists().map_err(|e| e.to_string())?;
    if new && !create {
        return Err("Project graph does not exist".into());
    }
    if !new && !readonly {
        upgrade::prepare(path)?;
        crate::project_storage::check_upgrade_recovery(path)?;
    }
    // A successful upgrade changes the file ID, so capture it after preparation.
    let before = if new {
        None
    } else {
        Some(file_id::at(&identity).map_err(|e| e.to_string())?)
    };
    let database = open_database(path, readonly)?;
    let file_id = file_id::at(&identity).map_err(|e| e.to_string())?;
    if before.is_some_and(|id| id != file_id) || database_identity(path)? != identity {
        return Err(REPLACED.into());
    }
    if new {
        let c = Connection::new(&database).map_err(|e| e.to_string())?;
        transaction(&c, || {
            for schema in [
                "CREATE NODE TABLE ProjectMeta(id STRING, version INT64, revision INT64, next_media INT64, next_tag INT64, PRIMARY KEY(id))",
                "CREATE NODE TABLE Dimension(id STRING, data STRING, PRIMARY KEY(id))",
                "CREATE NODE TABLE Tag(id INT64, data STRING, PRIMARY KEY(id))",
                "CREATE NODE TABLE Media(id INT64, path STRING, data STRING, PRIMARY KEY(id))",
                "CREATE NODE TABLE History(id INT64, data STRING, PRIMARY KEY(id))",
                "CREATE REL TABLE InDimension(FROM Tag TO Dimension)",
                "CREATE REL TABLE Parent(FROM Tag TO Tag)",
                "CREATE REL TABLE Assigned(FROM Media TO Tag)",
            ] {
                rows(&c, schema)?;
            }
            rows(
                &c,
                "CREATE (:ProjectMeta {id: 'project', version: 1, revision: 0, next_media: 0, next_tag: 0})",
            )?;
            Ok(())
        })?;
    }
    let handle = Arc::new(GraphDatabase {
        database: Mutex::new(database),
        file_id,
        readonly,
    });
    handles.insert(identity, Arc::downgrade(&handle));
    Ok(handle)
}

fn read(c: &Connection<'_>) -> Result<(TagStore, i64), String> {
    let meta = rows(
        c,
        "MATCH (m:ProjectMeta) RETURN m.id,m.version,m.revision,m.next_media,m.next_tag",
    )?;
    if meta.len() != 1 || text(&meta[0][0])? != "project" || number(&meta[0][1])? != VERSION {
        return Err(
            "Unsupported or invalid project graph version; the file has been preserved".into(),
        );
    }
    let mut store = TagStore {
        dimensions: Vec::new(),
        graph_revision: Some(number(&meta[0][2])?),
        next_id: number(&meta[0][4])?
            .try_into()
            .map_err(|_| "Invalid tag sequence")?,
        ..TagStore::default()
    };
    for row in rows(c, "MATCH (d:Dimension) RETURN d.id,d.data ORDER BY d.id")? {
        let dimension: TagDimension = decode(&row[1])?;
        if dimension.id.key() != text(&row[0])? {
            return Err("Invalid dimension identity".into());
        }
        store.dimensions.push(dimension);
    }
    store.dimensions.sort_by_key(|d| (d.order, d.id));
    for row in rows(c, "MATCH (t:Tag) RETURN t.id,t.data ORDER BY t.id")? {
        let rule: TagRule = decode(&row[1])?;
        if rule.id as i64 != number(&row[0])? {
            return Err("Invalid tag identity".into());
        }
        store.rules.push(rule);
    }
    let mut memberships = HashMap::new();
    for row in rows(
        c,
        "MATCH (t:Tag)-[:InDimension]->(d:Dimension) RETURN t.id,d.id",
    )? {
        if memberships
            .insert(number(&row[0])?, text(&row[1])?.to_owned())
            .is_some()
        {
            return Err("Duplicate dimension edge".into());
        }
    }
    let mut parents = HashMap::new();
    for row in rows(c, "MATCH (t:Tag)-[:Parent]->(p:Tag) RETURN t.id,p.id")? {
        if parents
            .insert(number(&row[0])?, number(&row[1])? as u64)
            .is_some()
        {
            return Err("Duplicate parent edge".into());
        }
    }
    for rule in &store.rules {
        if memberships.get(&(rule.id as i64)) != Some(&rule.tree.key())
            || parents.get(&(rule.id as i64)).copied() != rule.parent
        {
            return Err("Invalid tag relationships".into());
        }
    }
    let mut media = HashMap::new();
    for row in rows(c, "MATCH (m:Media) RETURN m.id,m.path,m.data ORDER BY m.id")? {
        let id = number(&row[0])?;
        let path = PathBuf::from(text(&row[1])?);
        let data: MediaData = decode(&row[2])?;
        if data.record.id != Some(id) || store.media_records.contains_key(&path) {
            return Err("Invalid media identity".into());
        }
        media.insert(id, path.clone());
        store.media_records.insert(path.clone(), data.record);
        if let Some(value) = data.original {
            store.original_names.insert(path.clone(), value);
        }
        if let Some(value) = data.date {
            store.manual_dates.insert(path.clone(), value);
        }
        if let Some(value) = data.label {
            store.display_labels.insert(path.clone(), value);
        }
        if data.marked {
            store.marks.insert(path, TagMark::default());
        }
    }
    for row in rows(c, "MATCH (m:Media)-[:Assigned]->(t:Tag) RETURN m.id,t.id")? {
        let path = media
            .get(&number(&row[0])?)
            .ok_or("Unknown assigned media")?;
        let id = number(&row[1])? as u64;
        let rule = store
            .rules
            .iter()
            .find(|r| r.id == id)
            .ok_or("Unknown assigned tag")?;
        let tree = rule.tree;
        let mut ancestors = store.ancestors(id)?;
        ancestors.push(id);
        let selected = store.marks.entry(path.clone()).or_default().path_mut(tree);
        if !selected.is_empty() {
            return Err("Multiple selected labels in one dimension".into());
        }
        *selected = ancestors;
    }
    for row in rows(c, "MATCH (h:History) RETURN h.id,h.data ORDER BY h.id")? {
        let mut history: Vec<Option<String>> = decode(&row[1])?;
        if history.len() == 6 {
            history.push(None);
        }
        if history.len() != 7
            || cell(&history, 0)?
                .parse::<i64>()
                .map_err(|e| e.to_string())?
                != number(&row[0])?
        {
            return Err("Invalid operation history".into());
        }
        store.history.push(history);
    }
    store.validate()?;
    Ok((store, number(&meta[0][3])?))
}

pub(super) fn load(path: &Path, readonly: bool) -> Result<TagStore, String> {
    let handle = open(path, readonly, false)?;
    let database = handle.lock_for(path)?;
    let c = Connection::new(&database).map_err(|e| e.to_string())?;
    let (mut store, _) = read(&c)?;
    store.database_origin = Some(database_identity(path)?);
    store.graph = Some(handle.clone());
    Ok(store)
}

pub(super) fn save(source: &TagStore, path: &Path) -> Result<TagStore, String> {
    source.validate()?;
    let handle = open(path, false, true)?;
    let database = handle.lock_for(path)?;
    let c = Connection::new(&database).map_err(|e| e.to_string())?;
    let identity = database_identity(path)?;
    let mut result = transaction(&c, || {
        let (old, mut next_media) = read(&c)?;
        let same_origin = source.database_origin.as_ref() == Some(&identity);
        if same_origin && source.graph_revision != old.graph_revision {
            return Err("Project metadata changed; reload before saving".into());
        }
        let mut next = source.clone();
        next.graph = None;
        let mut paths: Vec<_> = next
            .media_records
            .keys()
            .chain(next.marks.keys())
            .chain(next.original_names.keys())
            .chain(next.manual_dates.keys())
            .chain(next.display_labels.keys())
            .cloned()
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        paths.sort();
        let empty_target = old.graph_revision == Some(0);
        let mut used = HashSet::new();
        for path in &paths {
            let record = next.media_records.entry(path.clone()).or_default();
            let id = if same_origin || empty_target {
                record.id
            } else {
                old.media_records.get(path).and_then(|r| r.id)
            };
            if let Some(id) = id {
                next_media = next_media.max(id);
            }
            record.id = id;
        }
        for path in &paths {
            let record = next.media_records.get_mut(path).unwrap();
            let id = match record.id {
                Some(id) => id,
                None => {
                    next_media = next_media.checked_add(1).ok_or("Media IDs exhausted")?;
                    next_media
                }
            };
            if id <= 0 || id > 9_007_199_254_740_991 || !used.insert(id) {
                return Err("Invalid media ID".into());
            }
            record.id = Some(id);
        }
        if !empty_target {
            next.history = old.history.clone();
        }
        for row in &mut next.history {
            if row.len() == 6 {
                row.push(None);
            }
            if row[6]
                .as_ref()
                .and_then(|id| id.parse::<i64>().ok())
                .is_some_and(|id| !used.contains(&id))
            {
                row[6] = None;
            }
        }
        next.validate()?;
        let same_rules = next.rules == old.rules && next.dimensions == old.dimensions;
        if !same_rules {
            for table in ["Media", "Tag", "Dimension"] {
                rows(&c, &format!("MATCH (n:{table}) DETACH DELETE n"))?;
            }
            for dimension in &next.dimensions {
                run(
                    &c,
                    "CREATE (:Dimension {id: $id, data: $data})",
                    vec![
                        ("id", Value::String(dimension.id.key())),
                        ("data", json(dimension)?),
                    ],
                )?;
            }
            for rule in &next.rules {
                run(
                    &c,
                    "CREATE (:Tag {id: $id, data: $data})",
                    vec![("id", Value::Int64(rule.id as i64)), ("data", json(rule)?)],
                )?;
                run(
                    &c,
                    "MATCH (t:Tag {id: $id}),(d:Dimension {id: $dimension}) CREATE (t)-[:InDimension]->(d)",
                    vec![
                        ("id", Value::Int64(rule.id as i64)),
                        ("dimension", Value::String(rule.tree.key())),
                    ],
                )?;
            }
            for rule in &next.rules {
                if let Some(parent) = rule.parent {
                    run(
                        &c,
                        "MATCH (t:Tag {id: $id}),(p:Tag {id: $parent}) CREATE (t)-[:Parent]->(p)",
                        vec![
                            ("id", Value::Int64(rule.id as i64)),
                            ("parent", Value::Int64(parent as i64)),
                        ],
                    )?;
                }
            }
        } else {
            for record in old.media_records.values() {
                if let Some(id) = record.id
                    && !used.contains(&id)
                {
                    run(
                        &c,
                        "MATCH (m:Media {id: $id}) DETACH DELETE m",
                        vec![("id", Value::Int64(id))],
                    )?;
                }
            }
        }
        for path in paths {
            let record = next.media_records[&path].clone();
            let id = record.id.unwrap();
            if same_rules
                && old.media_records.get(&path) == Some(&record)
                && old.marks.get(&path) == next.marks.get(&path)
                && old.original_names.get(&path) == next.original_names.get(&path)
                && old.manual_dates.get(&path) == next.manual_dates.get(&path)
                && old.display_labels.get(&path) == next.display_labels.get(&path)
            {
                continue;
            }
            if same_rules {
                run(
                    &c,
                    "MATCH (m:Media {id: $id}) DETACH DELETE m",
                    vec![("id", Value::Int64(id))],
                )?;
            }
            let data = MediaData {
                record,
                original: next.original_names.get(&path).cloned(),
                date: next.manual_dates.get(&path).cloned(),
                label: next.display_labels.get(&path).cloned(),
                marked: next.marks.contains_key(&path),
            };
            run(
                &c,
                "CREATE (:Media {id: $id, path: $path, data: $data})",
                vec![
                    ("id", Value::Int64(id)),
                    (
                        "path",
                        Value::String(path.to_str().ok_or("Non-UTF8 media path")?.into()),
                    ),
                    ("data", json(&data)?),
                ],
            )?;
            if let Some(mark) = next.marks.get(&path) {
                for (_, selected) in mark.paths() {
                    if let Some(tag) = selected.last() {
                        run(
                            &c,
                            "MATCH (m:Media {id: $media}),(t:Tag {id: $tag}) CREATE (m)-[:Assigned]->(t)",
                            vec![
                                ("media", Value::Int64(id)),
                                ("tag", Value::Int64(*tag as i64)),
                            ],
                        )?;
                    }
                }
            }
        }
        if empty_target || next.history != old.history {
            for history in &next.history {
                write_history(&c, history)?;
            }
        }
        let revision = old
            .graph_revision
            .unwrap_or(0)
            .checked_add(1)
            .ok_or("Revision exhausted")?;
        run(
            &c,
            "MATCH (m:ProjectMeta {id: 'project'}) SET m.revision=$revision, m.next_media=$media, m.next_tag=$tag",
            vec![
                ("revision", Value::Int64(revision)),
                ("media", Value::Int64(next_media)),
                ("tag", Value::Int64(next.next_id as i64)),
            ],
        )?;
        next.graph_revision = Some(revision);
        next.forgotten_media.clear();
        Ok(next)
    })?;
    result.database_origin = Some(identity);
    result.graph = Some(handle.clone());
    Ok(result)
}

fn write_history(c: &Connection<'_>, row: &[Option<String>]) -> Result<(), String> {
    let id = cell(row, 0)?.parse::<i64>().map_err(|e| e.to_string())?;
    run(
        c,
        "MERGE (h:History {id: $id}) SET h.data=$data",
        vec![("id", Value::Int64(id)), ("data", json(&row)?)],
    )
}
fn check_status(status: &str) -> Result<(), String> {
    if matches!(status, "planned" | "moved" | "failed") {
        Ok(())
    } else {
        Err("Invalid operation status".into())
    }
}
pub(super) fn log_operation(
    path: &Path,
    old: &Path,
    new: &Path,
    status: &str,
    error: Option<&str>,
) -> Result<i64, String> {
    check_status(status)?;
    let handle = open(path, false, false)?;
    let database = handle.lock_for(path)?;
    let c = Connection::new(&database).map_err(|e| e.to_string())?;
    transaction(&c, || {
        let (store, _) = read(&c)?;
        let id = store
            .history
            .iter()
            .filter_map(|row| row[0].as_ref()?.parse::<i64>().ok())
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or("History IDs exhausted")?;
        write_history(
            &c,
            &[
                Some(id.to_string()),
                Some(old.to_str().ok_or("Invalid old path")?.into()),
                Some(new.to_str().ok_or("Invalid new path")?.into()),
                Some(status.into()),
                error.map(str::to_owned),
                Some(chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string()),
                store
                    .media_records
                    .get(old)
                    .and_then(|r| r.id)
                    .map(|id| id.to_string()),
            ],
        )?;
        Ok(id)
    })
}
pub(super) fn update_operation(
    path: &Path,
    id: i64,
    status: &str,
    error: Option<&str>,
) -> Result<(), String> {
    check_status(status)?;
    let handle = open(path, false, false)?;
    let database = handle.lock_for(path)?;
    let c = Connection::new(&database).map_err(|e| e.to_string())?;
    transaction(&c, || {
        let (mut store, _) = read(&c)?;
        let row = store
            .history
            .iter_mut()
            .find(|row| row[0].as_deref() == Some(&id.to_string()))
            .ok_or("Operation does not exist")?;
        row[3] = Some(status.into());
        row[4] = error.map(str::to_owned);
        row[5] = Some(chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string());
        write_history(&c, row)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Written by TagStore::save_project_refresh and log_directory_operation
    // with lbug 0.22.3. Use a real checkpoint, not a rewritten version field.
    fn old_graph(path: &Path) -> Vec<u8> {
        use std::io::Read;
        let mut bytes = Vec::new();
        let fixture = include_bytes!("tagging_graph/project-v49.lbug.gz");
        flate2::read::GzDecoder::new(&fixture[..])
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes[4..12], 49u64.to_le_bytes());
        fs::write(path, &bytes).unwrap();
        bytes
    }

    #[test]
    fn upgrade_preserves_the_old_graph_once_and_keeps_edits_across_reopens() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("project.lbug");
        let backups = directory.path().join("backups");
        let bytes = old_graph(&path);
        let media = Path::new("clip.mov");
        {
            let imported = TagStore::load_project_readonly(&path).unwrap();
            assert_eq!(imported.manual_dates[media], "20260102");
        }
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert!(!backups.exists());

        let mut upgraded = TagStore::load_project(&path).unwrap();
        let mut saved = fs::read_dir(&backups).unwrap();
        let backup = saved.next().unwrap().unwrap().path();
        assert!(saved.next().is_none());
        assert!(
            backup
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("project-before-upgrade-v49-")
        );
        assert_eq!(fs::read(&backup).unwrap(), bytes);
        let original = TagStore::load_project_readonly(&backup).unwrap();
        original.verify_migration(&upgraded).unwrap();
        assert_eq!(upgraded.history.len(), 1);
        assert_eq!(upgraded.media_records[media].id, Some(1));
        assert_eq!(upgraded.marks[media].path(TagTree::Category), &[1]);
        assert_eq!(upgraded.display_labels[media], "First take");
        upgraded
            .manual_dates
            .insert(media.into(), "20260103".into());
        upgraded.save_project_refresh(&path).unwrap();
        drop(upgraded);
        let current = lbug::get_storage_version().to_le_bytes();
        assert_eq!(fs::read(&path).unwrap()[4..12], current);
        assert_eq!(
            TagStore::load_project(&path).unwrap().manual_dates[media],
            "20260103"
        );
        assert_eq!(fs::read_dir(&backups).unwrap().count(), 1);
        drop(original);
        assert_eq!(fs::read(&backup).unwrap(), bytes);

        // Restore a copy as documented. Upgrading it again must keep both backups.
        fs::rename(&path, directory.path().join("upgraded.lbug")).unwrap();
        fs::copy(&backup, &path).unwrap();
        assert_eq!(
            TagStore::load_project(&path).unwrap().manual_dates[media],
            "20260102"
        );
        assert_eq!(fs::read_dir(&backups).unwrap().count(), 2);
        assert_eq!(fs::read(&backup).unwrap(), bytes);
    }

    #[test]
    fn upgrade_replaces_the_graph_while_an_open_reader_retains_the_original_bytes() {
        use std::io::Read;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("project.lbug");
        let original = old_graph(&path);
        let mut reader = fs::File::open(&path).unwrap();

        // Keep a second handle open through publication, including on Windows.
        upgrade::prepare(&path).unwrap();
        let mut retained = Vec::new();
        reader.read_to_end(&mut retained).unwrap();
        assert_eq!(retained, original);
        let current = lbug::get_storage_version().to_le_bytes();
        assert_eq!(fs::read(&path).unwrap()[4..12], current);
    }

    #[test]
    fn upgrade_preserves_a_replacement_with_the_same_size_and_timestamp() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("project.lbug");
        let displaced = directory.path().join("original.lbug");
        let staged = directory.path().join("staged.lbug");
        fs::write(&path, b"original").unwrap();
        fs::write(&staged, b"upgraded").unwrap();
        let source = upgrade::open_source(&path).unwrap();
        upgrade::lock_source(&source).unwrap();
        let original = source.metadata().unwrap();

        // Another application restores a different file at the project path.
        fs::rename(&path, &displaced).unwrap();
        fs::write(&path, b"replaced").unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(original.modified().unwrap())
            .unwrap();
        let current = fs::metadata(&path).unwrap();
        assert_eq!(current.len(), original.len());
        assert_eq!(current.modified().unwrap(), original.modified().unwrap());

        let error = upgrade::replace_if_unchanged(&path, &staged, source, &original).unwrap_err();
        assert!(
            error.to_string().contains("changed during upgrade"),
            "{error}"
        );
        assert_eq!(fs::read(&path).unwrap(), b"replaced");
        assert_eq!(fs::read(&displaced).unwrap(), b"original");
        assert_eq!(fs::read(&staged).unwrap(), b"upgraded");
    }

    #[test]
    fn upgrade_retains_the_actual_file_displaced_after_the_last_check() {
        let project = tempfile::tempdir().unwrap();
        let path = crate::project_storage::project_database_path(project.path());
        let directory = path.parent().unwrap();
        fs::create_dir(directory).unwrap();
        let work = tempfile::tempdir_in(directory).unwrap();
        let staged = work.path().join("project.lbug");
        let moved = directory.join("moved.lbug");
        fs::write(&path, b"original").unwrap();
        fs::write(&staged, b"upgraded").unwrap();
        let source = upgrade::open_source(&path).unwrap();
        upgrade::lock_source(&source).unwrap();
        let original = source.metadata().unwrap();

        // Simulate a replacement between the preflight and the OS exchange.
        fs::rename(&path, &moved).unwrap();
        fs::write(&path, b"external").unwrap();
        let error = upgrade::exchange_and_verify(&path, &staged, source, &original).unwrap_err();
        assert!(
            error.to_string().contains("changed during replacement"),
            "{error}"
        );
        drop(work);
        let other = path.with_added_extension("upgrade").join("exchange.lbug");
        assert_eq!(fs::read(&other).unwrap(), b"external");
        assert_eq!(fs::read(&moved).unwrap(), b"original");
        assert_eq!(fs::read(&path).unwrap(), b"upgraded");
        let error = TagStore::load_project(&path).unwrap_err();
        assert!(error.contains("interrupted"), "{error}");

        // Even a missing live name must not trigger empty project creation.
        fs::rename(&path, directory.join("saved.lbug")).unwrap();
        let result = crate::project_storage::open_project_database(project.path(), None, None);
        assert!(result.unwrap_err().contains("interrupted"));
        assert!(!path.exists());
        assert_eq!(fs::read(&other).unwrap(), b"external");
    }

    #[test]
    fn a_live_graph_handle_cannot_follow_a_replaced_database() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("project.lbug");
        let moved = directory.path().join("moved.lbug");
        TagStore::default().save_project(&path).unwrap();
        let active = TagStore::load_project(&path).unwrap();
        let reader = TagStore::load_project_readonly(&path).unwrap();
        assert!(Arc::ptr_eq(
            active.graph.as_ref().unwrap(),
            reader.graph.as_ref().unwrap()
        ));
        drop(reader);

        fs::rename(&path, &moved).unwrap();
        let replacement = old_graph(&path);
        assert!(matches!(
            active.graph.as_ref().unwrap().lock_for(&path),
            Err(error) if error == REPLACED
        ));
        assert_eq!(
            TagStore::load_project_readonly(&path).unwrap_err(),
            REPLACED
        );
        assert_eq!(TagStore::load_project(&path).unwrap_err(), REPLACED);
        assert_eq!(active.save_project(&path).unwrap_err(), REPLACED);
        // Opening a second descriptor by the renamed path could release the lock.
        let alias = TagStore::load_project_readonly(&moved).unwrap_err();
        assert!(alias.contains("another path"), "{alias}");
        drop(active);
        assert_eq!(fs::read(&path).unwrap(), replacement);
        assert!(!directory.path().join("backups").exists());
        let imported = TagStore::load_project_readonly(&path).unwrap();
        assert_eq!(imported.manual_dates[Path::new("clip.mov")], "20260102");
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_recovery_link_blocks_the_upgrade() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("project.lbug");
        let bytes = old_graph(&path);
        let recovery = path.with_added_extension("wal");
        let target = directory.path().join("offline.wal");
        std::os::unix::fs::symlink(&target, &recovery).unwrap();
        let error = TagStore::load_project(&path).unwrap_err();
        assert!(error.contains("previous app"), "{error}");
        assert_eq!(fs::read_link(&recovery).unwrap(), target);
        assert!(!target.exists());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert!(!directory.path().join("backups").exists());
    }

    #[test]
    fn upgrade_requires_a_standalone_graph_and_preserves_recovery_files() {
        for suffix in ["wal", "wal.checkpoint", "shadow", "pinned.tmp"] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("project.lbug");
            let bytes = old_graph(&path);
            let recovery = path.with_added_extension(suffix);
            fs::write(&recovery, b"pending").unwrap();
            let error = TagStore::load_project(&path).unwrap_err();
            assert!(error.contains("previous app"), "{error}");
            assert_eq!(fs::read(&path).unwrap(), bytes);
            assert_eq!(fs::read(&recovery).unwrap(), b"pending");
            assert!(!directory.path().join("backups").exists());
        }
    }

    #[test]
    fn failed_backup_leaves_original_and_unrelated_files_untouched() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("project.lbug");
        let bytes = old_graph(&path);
        let blocked = directory.path().join("backups");
        fs::write(&blocked, b"existing file").unwrap();
        let error = TagStore::load_project(&path).unwrap_err();
        assert!(error.contains("backup directory"), "{error}");
        assert_eq!(fs::read(&blocked).unwrap(), b"existing file");
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);
    }

    #[test]
    fn bad_or_future_storage_headers_are_preserved() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("project.lbug");
        let mut future = old_graph(&path);
        future[4..12].copy_from_slice(&(lbug::get_storage_version() + 1).to_le_bytes());
        for bytes in [b"invalid".to_vec(), b"LBUG".to_vec(), future] {
            fs::write(&path, &bytes).unwrap();
            assert!(TagStore::load_project(&path).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
            assert!(!directory.path().join("backups").exists());
        }
    }

    fn label(
        store: &mut TagStore,
        tree: TagTree,
        name: &str,
        key: &str,
        parent: Option<u64>,
    ) -> u64 {
        store
            .upsert(TagRule {
                id: 0,
                tree,
                parent,
                name: name.into(),
                shortcut: Some(key.into()),
                order: 0,
                ignore_short_media: Some(true),
            })
            .unwrap()
    }

    #[test]
    fn dimensions_reopen_with_scoped_shortcuts_stable_media_and_atomic_edits() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("project.lbug");
        let mut store = TagStore::default();
        let day = store
            .upsert_dimension(TagDimension {
                id: TagTree::Dimension(0),
                name: "Day".into(),
                order: 2,
            })
            .unwrap();
        let sport = store
            .upsert_dimension(TagDimension {
                id: TagTree::Dimension(0),
                name: "Sport's \"type\"".into(),
                order: 3,
            })
            .unwrap();
        let first = label(&mut store, day, "Day 1", "A", None);
        let running = label(&mut store, sport, "Running", "A", None);
        let child = label(
            &mut store,
            sport,
            "100m'); MATCH (n) DETACH DELETE n; //",
            "I",
            Some(running),
        );
        let video = Path::new("meeting/赛跑.mov");
        store.apply(video, first).unwrap();
        store.apply(video, child).unwrap();
        store
            .display_labels
            .insert(video.into(), "A runner.mov".into());
        store.manual_dates.insert(video.into(), "20261114".into());
        store.original_names.insert(video.into(), "original".into());
        store.save_project_refresh(&path).unwrap();
        let id = store.media_records[video].id;
        let mut stale = store.clone();
        let before = store.rules_revision();
        let mut invalid = store.clone();
        assert!(
            invalid
                .upsert(TagRule {
                    id: 0,
                    tree: day,
                    parent: None,
                    name: "Duplicate binding".into(),
                    shortcut: Some("A".into()),
                    order: 1,
                    ignore_short_media: None
                })
                .is_err()
        );
        assert_eq!(invalid.rules_revision(), before);
        store.clear(video, day);
        store.save_project_refresh(&path).unwrap();
        assert!(stale.save_project_refresh(&path).is_err());
        let moved = PathBuf::from("relocated/赛跑.mov");
        store.relocate_media_record(video, moved.clone());
        store.save_project_refresh(&path).unwrap();
        assert_eq!(store.media_records[&moved].id, id);
        drop(invalid);
        drop(stale);
        drop(store);
        let loaded = TagStore::load_project(&path).unwrap();
        assert_eq!(loaded.shortcut_target_in(day, "A"), Some(first));
        assert_eq!(loaded.shortcut_target_in(sport, "A"), Some(running));
        assert_eq!(loaded.shortcut_target("A"), None);
        assert!(loaded.marks[&moved].path(day).is_empty());
        assert_eq!(loaded.marks[&moved].path(sport), &[running, child]);
        assert_eq!(loaded.media_records[&moved].id, id);
        assert_eq!(loaded.display_labels[&moved], "A runner.mov");
        assert_eq!(loaded.manual_dates[&moved], "20261114");
        let export = directory.path().join("export.lbug");
        loaded.export_project(&export).unwrap();
        assert!(loaded.export_project(&export).is_err());
        loaded
            .verify_migration(&TagStore::load_project_readonly(&export).unwrap())
            .unwrap();
        let preset = crate::preset::Preset::new(&loaded);
        let mut imported = TagStore::default();
        preset.apply(&mut imported).unwrap();
        assert_eq!(imported.dimensions.len(), 4);
        assert!(
            imported
                .rules
                .iter()
                .any(|r| r.name == "Running" && r.shortcut.as_deref() == Some("A"))
        );
        let local_dimensions = imported.dimensions.clone();
        let running = imported
            .rules
            .iter()
            .find(|rule| rule.name == "Running")
            .unwrap()
            .id;
        imported.apply(Path::new("keep.mov"), running).unwrap();
        let assignments = imported.marks.clone();
        for dimension in &mut imported.dimensions {
            dimension.order = 100 - dimension.order;
        }
        imported
            .dimensions
            .sort_by_key(|dimension| (dimension.order, dimension.id));
        preset.apply(&mut imported).unwrap();
        assert_eq!(
            imported.dimensions, local_dimensions,
            "preset order must replace the local order while keeping local IDs"
        );
        assert_eq!(imported.marks, assignments);
    }

    #[test]
    fn migration_preserves_all_legacy_metadata_history_and_source_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let project = directory.path().join("project");
        fs::create_dir(&project).unwrap();
        let source = project.join(".dit-folder/project.sqlite3");
        let mut original = TagStore::default();
        let category = label(
            &mut original,
            TagTree::Category,
            "Sports meeting",
            "R",
            None,
        );
        let shot = label(&mut original, TagTree::Shot, "Close up", "I", None);
        let media = Path::new("clip.mov");
        fs::write(project.join(media), b"unchanged original source").unwrap();
        original.apply(media, category).unwrap();
        original.apply(media, shot).unwrap();
        original
            .display_labels
            .insert(media.into(), "20261114-clip.mov".into());
        original
            .manual_dates
            .insert(media.into(), "20261114".into());
        original
            .original_names
            .insert(media.into(), "Original".into());
        original.media_records.insert(
            media.into(),
            MediaRecord {
                id: None,
                size_bytes: Some(25),
                first_chunk_sha256: Some("a".repeat(64)),
                hashed_bytes: Some(25),
            },
        );
        original.save_sqlite_refresh(&source).unwrap();
        let operation = TagStore::log_directory_operation(
            &source,
            media,
            Path::new("next.mov"),
            "planned",
            None,
        )
        .unwrap();
        TagStore::update_directory_operation(
            &source,
            operation,
            "failed",
            Some("Destination exists"),
        )
        .unwrap();
        let original = TagStore::load_sqlite_readonly(&source).unwrap();
        let bytes = fs::read(&source).unwrap();
        let (path, mut graph) =
            crate::project_storage::open_project_database(&project, None, None).unwrap();
        original.verify_migration(&graph).unwrap();
        assert_eq!(graph.history.len(), 1);
        assert_eq!(fs::read(&source).unwrap(), bytes);
        assert_eq!(
            fs::read(project.join(media)).unwrap(),
            b"unchanged original source"
        );
        let log =
            TagStore::log_directory_operation(&path, media, Path::new("next.mov"), "planned", None)
                .unwrap();
        TagStore::update_directory_operation(&path, log, "failed", Some("collision")).unwrap();
        // Export must include history completed after this in-memory snapshot,
        // even when the user chooses an extension other than .lbug.
        let export = directory.path().join("metadata.backup");
        graph.export_project(&export).unwrap();
        let exported = TagStore::load_project_readonly(&export).unwrap();
        assert_eq!(exported.history.len(), 2);
        assert_eq!(exported.history[1][3].as_deref(), Some("failed"));
        assert_eq!(exported.history[1][4].as_deref(), Some("collision"));
        assert_eq!(
            exported.media_records[media].id,
            graph.media_records[media].id
        );
        graph.apply(media, shot).unwrap();
        graph.save_project_refresh(&path).unwrap();
        assert_eq!(graph.history.len(), 2);
        assert_eq!(graph.history[1][3].as_deref(), Some("failed"));
        drop(graph);
        let (_, reopened) =
            crate::project_storage::open_project_database(&project, None, None).unwrap();
        assert_eq!(reopened.history.len(), 2);
        assert_eq!(
            reopened.media_records[media].id,
            original.media_records[media].id
        );
        assert_eq!(
            fs::read_dir(project.join(".dit-folder/backups"))
                .unwrap()
                .count(),
            1
        );
    }
}
