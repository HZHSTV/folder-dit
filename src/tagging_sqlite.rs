//! Transactional SQLite schema v2 and compatibility with the legacy flat tables.
use super::*;

type Db = *mut libsqlite3_sys::sqlite3;
const SCHEMA: &str = include_str!("tagging_schema.sql");
const VERSION: i64 = 2;

fn version(db: Db) -> Result<i64, String> {
    let rows = query(db, "PRAGMA user_version")?;
    let version = cell(rows.first().ok_or("无法读取数据库版本")?, 0)?
        .parse::<i64>()
        .map_err(|e| e.to_string())?;
    if !(0..=VERSION).contains(&version) {
        return Err(format!("不支持数据库版本 {version}；当前版本为 {VERSION}"));
    }
    Ok(version)
}

fn transaction<T>(db: Db, operation: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    transaction_with_begin(db, "BEGIN IMMEDIATE", operation)
}

fn transaction_with_begin<T>(
    db: Db,
    begin: &str,
    operation: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    execute(db, begin)?;
    match operation() {
        Ok(value) => match execute(db, "COMMIT") {
            Ok(()) => Ok(value),
            Err(error) => {
                let _ = execute(db, "ROLLBACK");
                Err(error)
            }
        },
        Err(error) => {
            let _ = execute(db, "ROLLBACK");
            Err(error)
        }
    }
}

fn table_exists(db: Db, table: &str) -> Result<bool, String> {
    Ok(!query(
        db,
        &format!(
            "SELECT name FROM sqlite_master WHERE type='table' AND name={}",
            sql_text(table)?
        ),
    )?
    .is_empty())
}

fn rows_if(db: Db, table: &str, sql: &str) -> Result<Vec<Vec<Option<String>>>, String> {
    if table_exists(db, table)? {
        query(db, sql)
    } else {
        Ok(Vec::new())
    }
}

fn read_history(db: Db) -> Result<Vec<Vec<Option<String>>>, String> {
    if !table_exists(db, "directory_operations")? {
        return Ok(Vec::new());
    }
    let has_media = query(db, "PRAGMA table_info(directory_operations)")?
        .iter()
        .any(|row| optional_cell(row, 1) == Some("media_id"));
    query(
        db,
        &format!(
            "SELECT id,old_path,new_path,status,error,updated_at,{} FROM directory_operations ORDER BY id",
            if has_media { "media_id" } else { "NULL" }
        ),
    )
}

fn check_integrity(db: Db) -> Result<(), String> {
    let rows = query(db, "PRAGMA quick_check")?;
    if rows.len() != 1 || cell(&rows[0], 0)? != "ok" {
        return Err("SQLite 完整性检查失败".into());
    }
    if !query(db, "PRAGMA foreign_key_check")?.is_empty() {
        return Err("SQLite 外键关系无效".into());
    }
    Ok(())
}

pub(super) fn load(db: Db, writable: bool) -> Result<TagStore, String> {
    version(db)?;
    if writable {
        transaction(db, || {
            ensure_schema(db, version(db)?)?;
            read_normalized(db)
        })
    } else {
        // All tables belong to one source snapshot even while another process saves.
        transaction_with_begin(db, "BEGIN", || {
            if version(db)? == VERSION {
                read_normalized(db)
            } else {
                read_legacy(db, false)
            }
        })
    }
}

pub(super) fn save(db: Db, store: &TagStore, trust_ids: bool) -> Result<TagStore, String> {
    version(db)?;
    transaction(db, || {
        ensure_schema(db, version(db)?)?;
        write_store(db, store, trust_ids)?;
        read_normalized(db)
    })
}

fn ensure_schema(db: Db, current: i64) -> Result<(), String> {
    if current == VERSION {
        return Ok(());
    }
    let old = read_legacy(db, true)?;
    let history = rows_if(
        db,
        "directory_operations",
        "SELECT id,old_path,new_path,status,error,updated_at FROM directory_operations ORDER BY id",
    )?;
    let sequence = if table_exists(db, "sqlite_sequence")? {
        query(
            db,
            "SELECT seq FROM sqlite_sequence WHERE name='directory_operations'",
        )?
        .first()
        .map(|row| cell(row, 0).and_then(|s| s.parse::<i64>().map_err(|e| e.to_string())))
        .transpose()?
    } else {
        None
    };
    // Everything below, including DDL and user_version, belongs to the caller's transaction.
    execute(
        db,
        "DROP TABLE IF EXISTS media_labels; DROP TABLE IF EXISTS media_origins; DROP TABLE IF EXISTS manual_dates; DROP TABLE IF EXISTS media_marks; DROP TABLE IF EXISTS directory_operations; DROP TABLE IF EXISTS tag_rules;",
    )?;
    execute(db, SCHEMA)?;
    write_store(db, &old, false)?;
    for row in history {
        if row.len() != 6 {
            return Err("目录操作历史记录字段无效".into());
        }
        let id = cell(&row, 0)?.parse::<i64>().map_err(|e| e.to_string())?;
        let old_path = sql_text(cell(&row, 1)?)?;
        let new_path = sql_text(cell(&row, 2)?)?;
        execute(
            db,
            &format!(
                "INSERT INTO directory_operations(id,media_id,old_path,new_path,status,error,updated_at) VALUES ({id},(SELECT id FROM media WHERE relative_path={old_path}),{old_path},{new_path},{},{},{});",
                sql_text(cell(&row, 3)?)?,
                nullable_text(optional_cell(&row, 4))?,
                sql_text(cell(&row, 5)?)?
            ),
        )?;
    }
    if let Some(sequence) = sequence {
        execute(
            db,
            &format!(
                "UPDATE sqlite_sequence SET seq=max(seq,{sequence}) WHERE name='directory_operations'; INSERT INTO sqlite_sequence(name,seq) SELECT 'directory_operations',{sequence} WHERE NOT EXISTS(SELECT 1 FROM sqlite_sequence WHERE name='directory_operations');"
            ),
        )?;
    }
    execute(db, "PRAGMA user_version=2")?;
    read_normalized(db)?;
    Ok(())
}

fn parse_tree(value: &str) -> Result<TagTree, String> {
    match value {
        "C" => Ok(TagTree::Category),
        "S" => Ok(TagTree::Shot),
        _ => Err("SQLite 标签树无效".into()),
    }
}

fn parse_rule(row: &[Option<String>], tree: TagTree, has_tree: bool) -> Result<TagRule, String> {
    let offset = usize::from(has_tree);
    let id = cell(row, 0)?.parse::<u64>().map_err(|e| e.to_string())?;
    Ok(TagRule {
        id,
        tree,
        parent: optional_cell(row, 1 + offset)
            .map(|s| s.parse::<u64>().map_err(|e| e.to_string()))
            .transpose()?,
        name: cell(row, 2 + offset)?.to_owned(),
        shortcut: optional_cell(row, 3 + offset).map(str::to_owned),
        order: cell(row, 4 + offset)?
            .parse::<u32>()
            .map_err(|e| e.to_string())?,
        ignore_short_media: optional_cell(row, 5 + offset)
            .map(|s| match s {
                "0" => Ok(false),
                "1" => Ok(true),
                _ => Err("SQLite 极短规则无效".to_string()),
            })
            .transpose()?,
    })
}

fn read_legacy(db: Db, allow_empty: bool) -> Result<TagStore, String> {
    let tables = query(
        db,
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
    )?;
    let recognized = [
        "tag_rules",
        "media_marks",
        "media_origins",
        "manual_dates",
        "media_labels",
        "directory_operations",
    ];
    if !tables
        .iter()
        .any(|row| optional_cell(row, 0).is_some_and(|name| recognized.contains(&name)))
        && (!allow_empty || !tables.is_empty())
    {
        return Err("数据库不包含 Folder DIT 标签记录".into());
    }
    let mut store = TagStore::default();
    for row in rows_if(
        db,
        "tag_rules",
        "SELECT id,tree,parent_id,name,shortcut,sort_order,ignore_short_media FROM tag_rules ORDER BY id",
    )? {
        if row.len() != 7 {
            return Err("SQLite 标签记录字段无效".into());
        }
        let rule = parse_rule(&row, parse_tree(cell(&row, 1)?)?, true)?;
        store.next_id = store.next_id.max(rule.id);
        store.rules.push(rule);
    }
    for row in rows_if(
        db,
        "media_marks",
        "SELECT relative_path,category_path,shot_path FROM media_marks",
    )? {
        store.marks.insert(
            PathBuf::from(cell(&row, 0)?),
            TagMark {
                category: parse_ids(cell(&row, 1)?)?,
                shot: parse_ids(cell(&row, 2)?)?,
                ..TagMark::default()
            },
        );
    }
    for (table, column, target) in [
        ("media_labels", "display_label", &mut store.display_labels),
        ("media_origins", "original_stem", &mut store.original_names),
        ("manual_dates", "date", &mut store.manual_dates),
    ] {
        for row in rows_if(
            db,
            table,
            &format!("SELECT relative_path,{column} FROM {table}"),
        )? {
            target.insert(PathBuf::from(cell(&row, 0)?), cell(&row, 1)?.to_owned());
        }
    }
    for path in all_paths(&store) {
        store.media_records.entry(path).or_default();
    }
    store.history = read_history(db)?;
    store.validate()?;
    validate_media(&store)?;
    Ok(store)
}

fn read_normalized(db: Db) -> Result<TagStore, String> {
    check_integrity(db)?;
    let mut store = TagStore::default();
    for row in query(
        db,
        "SELECT id,relative_path,size_bytes,first_chunk_sha256 FROM media ORDER BY id",
    )? {
        let id = cell(&row, 0)?.parse::<i64>().map_err(|e| e.to_string())?;
        store.media_records.insert(
            PathBuf::from(cell(&row, 1)?),
            MediaRecord {
                id: Some(id),
                size_bytes: optional_u64(&row, 2)?,
                first_chunk_sha256: optional_cell(&row, 3).map(str::to_owned),
                hashed_bytes: optional_u64(&row, 2)?
                    .map(|size| size.min(crate::media_identity::FIRST_CHUNK_BYTES)),
            },
        );
    }
    let mut rules = HashMap::new();
    for row in query(
        db,
        "SELECT id,parent_id,name,shortcut,sort_order,ignore_short_media FROM tag_rules ORDER BY id",
    )? {
        let rule = parse_rule(&row, TagTree::Category, false)?;
        store.next_id = store.next_id.max(rule.id);
        rules.insert(rule.id, rule);
    }
    let mut roots = HashMap::new();
    for row in query(db, "SELECT tag_id,tree_code FROM tag_tree_roots")? {
        let id = cell(&row, 0)?.parse::<u64>().map_err(|e| e.to_string())?;
        let rule = rules.get(&id).ok_or("根标签不存在")?;
        if rule.parent.is_some() {
            return Err("子标签不能声明标签树归属".into());
        }
        roots.insert(id, parse_tree(cell(&row, 1)?)?);
    }
    for rule in rules.values() {
        let mut current = rule.id;
        let mut seen = HashSet::new();
        let tree = loop {
            if !seen.insert(current) {
                return Err("标签父子关系存在循环".into());
            }
            let ancestor = rules.get(&current).ok_or("父标签不存在")?;
            match ancestor.parent {
                Some(parent) => current = parent,
                None => break *roots.get(&current).ok_or("根标签缺少标签树归属")?,
            }
        };
        let mut rule = rule.clone();
        rule.tree = tree;
        store.rules.push(rule);
    }
    store.rules.sort_by_key(|rule| rule.id);
    for row in query(
        db,
        "SELECT media.relative_path,a.tag_id FROM media_tag_assignments a JOIN media ON media.id=a.media_id ORDER BY a.media_id,a.tag_id",
    )? {
        let id = cell(&row, 1)?.parse::<u64>().map_err(|e| e.to_string())?;
        let tree = store
            .rules
            .iter()
            .find(|rule| rule.id == id)
            .ok_or("素材引用了不存在的标签")?
            .tree;
        let mut ancestors = store.ancestors(id)?;
        ancestors.push(id);
        let mark = store
            .marks
            .entry(PathBuf::from(cell(&row, 0)?))
            .or_default();
        let selected = mark.path_mut(tree);
        if !selected.is_empty() {
            return Err("同一素材的标签树存在多个已选节点".into());
        }
        *selected = ancestors;
    }
    for (table, column, target) in [
        ("media_labels", "display_label", &mut store.display_labels),
        ("media_origins", "original_stem", &mut store.original_names),
        ("manual_dates", "date", &mut store.manual_dates),
    ] {
        for row in query(
            db,
            &format!(
                "SELECT media.relative_path,child.{column} FROM {table} child JOIN media ON media.id=child.media_id"
            ),
        )? {
            target.insert(PathBuf::from(cell(&row, 0)?), cell(&row, 1)?.to_owned());
        }
    }
    store.history = read_history(db)?;
    store.validate()?;
    validate_media(&store)?;
    Ok(store)
}

fn optional_u64(row: &[Option<String>], index: usize) -> Result<Option<u64>, String> {
    optional_cell(row, index)
        .map(|s| s.parse::<u64>().map_err(|e| e.to_string()))
        .transpose()
}

fn all_paths(store: &TagStore) -> HashSet<PathBuf> {
    store
        .media_records
        .keys()
        .chain(store.marks.keys())
        .chain(store.display_labels.keys())
        .chain(store.original_names.keys())
        .chain(store.manual_dates.keys())
        .cloned()
        .collect()
}

pub(super) fn validate_media(store: &TagStore) -> Result<(), String> {
    for path in all_paths(store) {
        use std::path::Component;
        if path.as_os_str().is_empty()
            || path
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
            || path.to_str().is_none_or(|s| s.contains('\0'))
        {
            return Err("素材路径必须是有效的项目相对路径".into());
        }
    }
    let mut ids = HashSet::new();
    for record in store.media_records.values() {
        if let Some(id) = record.id
            && (id <= 0 || !ids.insert(id))
        {
            return Err("素材 ID 无效或重复".into());
        }
        match (
            record.size_bytes,
            record.first_chunk_sha256.as_deref(),
            record.hashed_bytes,
        ) {
            (None, None, None) => {}
            (Some(size), Some(hash), Some(count))
                if size <= i64::MAX as u64
                    && count == size.min(crate::media_identity::FIRST_CHUNK_BYTES)
                    && hash.len() == 64
                    && hash
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) => {}
            _ => return Err("素材首块 SHA-256 记录无效".into()),
        }
    }
    Ok(())
}

fn nullable_text(value: Option<&str>) -> Result<String, String> {
    value
        .map(sql_text)
        .transpose()
        .map(|s| s.unwrap_or_else(|| "NULL".into()))
}
fn nullable_number(value: Option<u64>) -> String {
    value
        .map(|n| n.to_string())
        .unwrap_or_else(|| "NULL".into())
}

fn write_store(db: Db, store: &TagStore, trust_ids: bool) -> Result<(), String> {
    store.validate()?;
    validate_media(store)?;
    let mut paths: Vec<_> = all_paths(store).into_iter().collect();
    paths.sort();
    for (path, id) in &store.forgotten_media {
        if trust_ids && id.is_some() {
            execute(db, &format!("DELETE FROM media WHERE id={}", id.unwrap()))?;
        } else {
            execute(
                db,
                &format!(
                    "DELETE FROM media WHERE relative_path={}",
                    sql_text(path.to_str().ok_or("素材路径无效")?)?
                ),
            )?;
        }
    }
    // Stage renames first so swaps of two stable identities cannot collide.
    if trust_ids {
        for path in &paths {
            if let Some(id) = store.media_records.get(path).and_then(|record| record.id) {
                let rows = query(
                    db,
                    &format!("SELECT relative_path FROM media WHERE id={id}"),
                )?;
                if let Some(row) = rows.first()
                    && cell(row, 0)? != path.to_str().ok_or("素材路径无效")?
                {
                    let staged = format!(".dit-folder-id-staging-{id}-{}", std::process::id());
                    execute(
                        db,
                        &format!(
                            "UPDATE media SET relative_path={} WHERE id={id}",
                            sql_text(&staged)?
                        ),
                    )?;
                }
            }
        }
    }
    for path in &paths {
        let path_sql = sql_text(path.to_str().ok_or("素材路径无效")?)?;
        let record = store.media_records.get(path);
        let stable_id = if trust_ids {
            record.and_then(|record| record.id)
        } else {
            None
        };
        let stable_exists = if let Some(id) = stable_id {
            !query(db, &format!("SELECT id FROM media WHERE id={id}"))?.is_empty()
        } else {
            false
        };
        if stable_exists {
            execute(
                db,
                &format!(
                    "UPDATE media SET relative_path={path_sql} WHERE id={}",
                    stable_id.unwrap()
                ),
            )?;
        } else {
            execute(
                db,
                &format!(
                    "INSERT INTO media(relative_path) VALUES ({path_sql}) ON CONFLICT(relative_path) DO NOTHING"
                ),
            )?;
        }
        if let Some(record) = record.filter(|record| record.first_chunk_sha256.is_some()) {
            let may_update = trust_ids || query(db,&format!("SELECT id FROM media WHERE relative_path={path_sql} AND first_chunk_sha256 IS NOT NULL"))?.is_empty();
            if may_update {
                execute(
                    db,
                    &format!(
                        "UPDATE media SET size_bytes={},first_chunk_sha256={} WHERE relative_path={path_sql}",
                        nullable_number(record.size_bytes),
                        nullable_text(record.first_chunk_sha256.as_deref())?
                    ),
                )?;
            }
        }
    }
    execute(
        db,
        "DELETE FROM media_tag_assignments; DELETE FROM tag_tree_roots; DELETE FROM tag_rules; DELETE FROM media_labels; DELETE FROM media_origins; DELETE FROM manual_dates;",
    )?;
    for rule in &store.rules {
        execute(
            db,
            &format!(
                "INSERT INTO tag_rules(id,parent_id,name,shortcut,sort_order,ignore_short_media) VALUES ({},{},{},{},{},{});",
                rule.id,
                nullable_number(rule.parent),
                sql_text(&rule.name)?,
                nullable_text(rule.shortcut.as_deref())?,
                rule.order,
                rule.ignore_short_media
                    .map(|b| if b { "1" } else { "0" })
                    .unwrap_or("NULL")
            ),
        )?;
    }
    for rule in &store.rules {
        if rule.parent.is_none() {
            execute(
                db,
                &format!(
                    "INSERT INTO tag_tree_roots(tag_id,tree_code) VALUES ({},'{}')",
                    rule.id,
                    rule.tree.code()
                ),
            )?;
        }
    }
    for (path, mark) in &store.marks {
        let media = format!(
            "(SELECT id FROM media WHERE relative_path={})",
            sql_text(path.to_str().ok_or("素材路径无效")?)?
        );
        for id in [mark.category.last(), mark.shot.last()]
            .into_iter()
            .flatten()
        {
            execute(
                db,
                &format!(
                    "INSERT INTO media_tag_assignments(media_id,tag_id) VALUES ({media},{id})"
                ),
            )?;
        }
    }
    for (table, column, values) in [
        ("media_labels", "display_label", &store.display_labels),
        ("media_origins", "original_stem", &store.original_names),
        ("manual_dates", "date", &store.manual_dates),
    ] {
        for (path, value) in values {
            execute(
                db,
                &format!(
                    "INSERT INTO {table}(media_id,{column}) VALUES ((SELECT id FROM media WHERE relative_path={}),{})",
                    sql_text(path.to_str().ok_or("素材路径无效")?)?,
                    sql_text(value)?
                ),
            )?;
        }
    }
    Ok(())
}

pub(super) fn log_operation(
    db: Db,
    old: &Path,
    new: &Path,
    status: &str,
    error: Option<&str>,
) -> Result<i64, String> {
    version(db)?;
    transaction(db, || {
        ensure_schema(db, version(db)?)?;
        let old = sql_text(old.to_str().ok_or("目录操作路径不是有效的 UTF-8 文本")?)?;
        let new = sql_text(new.to_str().ok_or("目录操作路径不是有效的 UTF-8 文本")?)?;
        execute(
            db,
            &format!(
                "INSERT INTO directory_operations(media_id,old_path,new_path,status,error) VALUES ((SELECT id FROM media WHERE relative_path={old}),{old},{new},{},{})",
                sql_text(status)?,
                nullable_text(error)?
            ),
        )?;
        let rows = query(db, "SELECT last_insert_rowid()")?;
        check_integrity(db)?;
        cell(rows.first().ok_or("无法读取目录操作编号")?, 0)?
            .parse::<i64>()
            .map_err(|e| e.to_string())
    })
}

pub(super) fn update_operation(
    db: Db,
    id: i64,
    status: &str,
    error: Option<&str>,
) -> Result<(), String> {
    version(db)?;
    transaction(db, || {
        ensure_schema(db, version(db)?)?;
        execute(
            db,
            &format!(
                "UPDATE directory_operations SET status={},error={},updated_at=CURRENT_TIMESTAMP WHERE id={id}",
                sql_text(status)?,
                nullable_text(error)?
            ),
        )?;
        check_integrity(db)
    })
}
