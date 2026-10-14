use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString};
use std::fs;
use std::os::raw::{c_char, c_int, c_void};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagTree {
    Category,
    Shot,
}

impl TagTree {
    fn code(self) -> &'static str {
        match self {
            Self::Category => "C",
            Self::Shot => "S",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagRule {
    pub id: u64,
    pub tree: TagTree,
    pub parent: Option<u64>,
    pub name: String,
    pub shortcut: Option<String>,
    pub order: u32,
    pub ignore_short_media: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TagMark {
    pub category: Vec<u64>,
    pub shot: Vec<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct TagStore {
    pub rules: Vec<TagRule>,
    pub marks: HashMap<PathBuf, TagMark>,
    pub original_names: HashMap<PathBuf, String>,
    pub manual_dates: HashMap<PathBuf, String>,
    next_id: u64,
}

impl TagStore {
    pub fn load_sqlite(path: &Path) -> Result<Self, String> {
        Self::load_sqlite_mode(path, true)
    }

    pub fn load_sqlite_readonly(path: &Path) -> Result<Self, String> {
        if !path.is_file() {
            return Err("所选文件不是有效的 SQLite 数据库文件".into());
        }
        Self::load_sqlite_mode(path, false)
    }

    fn load_sqlite_mode(path: &Path, initialize_schema: bool) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self::default());
        }
        with_database_mode(path, initialize_schema, |db| {
            if initialize_schema {
                execute(db, "CREATE TABLE IF NOT EXISTS tag_rules (id INTEGER PRIMARY KEY, tree TEXT NOT NULL, parent_id INTEGER, name TEXT NOT NULL, shortcut TEXT, sort_order INTEGER NOT NULL, ignore_short_media INTEGER);
                    CREATE TABLE IF NOT EXISTS media_marks (relative_path TEXT PRIMARY KEY, category_path TEXT NOT NULL, shot_path TEXT NOT NULL);
                    CREATE TABLE IF NOT EXISTS media_origins (relative_path TEXT PRIMARY KEY, original_stem TEXT NOT NULL);
                    CREATE TABLE IF NOT EXISTS manual_dates (relative_path TEXT PRIMARY KEY, date TEXT NOT NULL);")?;
            }
            let rules = query(
                db,
                "SELECT id, tree, parent_id, name, shortcut, sort_order, ignore_short_media FROM tag_rules ORDER BY id",
            )?;
            let marks = query(
                db,
                "SELECT relative_path, category_path, shot_path FROM media_marks ORDER BY relative_path",
            )?;
            let origins = query(
                db,
                "SELECT relative_path, original_stem FROM media_origins ORDER BY relative_path",
            )?;
            let manual_dates = query(
                db,
                "SELECT relative_path, date FROM manual_dates ORDER BY relative_path",
            )?;
            let mut store = Self::default();
            for row in rules {
                if row.len() != 7 {
                    return Err("SQLite 标签记录字段无效".into());
                }
                let id = cell(&row, 0)?.parse::<u64>().map_err(|e| e.to_string())?;
                let tree = match cell(&row, 1)? {
                    "C" => TagTree::Category,
                    "S" => TagTree::Shot,
                    _ => return Err("SQLite 标签树无效".into()),
                };
                let parent = optional_cell(&row, 2)
                    .map(|value| value.parse::<u64>().map_err(|e| e.to_string()))
                    .transpose()?;
                let shortcut = optional_cell(&row, 4).map(str::to_owned);
                let ignore_short_media = optional_cell(&row, 6)
                    .map(|value| match value {
                        "1" => Ok::<bool, String>(true),
                        "0" => Ok::<bool, String>(false),
                        _ => Err::<bool, String>("SQLite 极短规则无效".into()),
                    })
                    .transpose()?;
                store.rules.push(TagRule {
                    id,
                    tree,
                    parent,
                    name: cell(&row, 3)?.to_string(),
                    shortcut,
                    order: cell(&row, 5)?.parse::<u32>().map_err(|e| e.to_string())?,
                    ignore_short_media,
                });
                store.next_id = store.next_id.max(id);
            }
            store.clear_reserved_shortcuts();
            for row in marks {
                if row.len() != 3 {
                    return Err("SQLite 素材标记字段无效".into());
                }
                store.marks.insert(
                    PathBuf::from(cell(&row, 0)?),
                    TagMark {
                        category: parse_ids(cell(&row, 1)?)?,
                        shot: parse_ids(cell(&row, 2)?)?,
                    },
                );
            }
            for row in origins {
                if row.len() != 2 {
                    return Err("SQLite 原始文件名记录字段无效".into());
                }
                store
                    .original_names
                    .insert(PathBuf::from(cell(&row, 0)?), cell(&row, 1)?.to_string());
            }
            for row in manual_dates {
                if row.len() != 2 {
                    return Err("SQLite 手动日期记录字段无效".into());
                }
                store
                    .manual_dates
                    .insert(PathBuf::from(cell(&row, 0)?), cell(&row, 1)?.to_string());
            }
            store.validate()?;
            Ok(store)
        })
    }

    pub fn save_sqlite(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("无法创建数据库目录：{e}"))?;
        }
        with_database(path, |db| {
            execute(db, "PRAGMA journal_mode=WAL;
                PRAGMA synchronous=FULL;
                CREATE TABLE IF NOT EXISTS tag_rules (id INTEGER PRIMARY KEY, tree TEXT NOT NULL, parent_id INTEGER, name TEXT NOT NULL, shortcut TEXT, sort_order INTEGER NOT NULL, ignore_short_media INTEGER);
                CREATE TABLE IF NOT EXISTS media_marks (relative_path TEXT PRIMARY KEY, category_path TEXT NOT NULL, shot_path TEXT NOT NULL);
                CREATE TABLE IF NOT EXISTS media_origins (relative_path TEXT PRIMARY KEY, original_stem TEXT NOT NULL);
                CREATE TABLE IF NOT EXISTS manual_dates (relative_path TEXT PRIMARY KEY, date TEXT NOT NULL);")?;
            execute(
                db,
                "BEGIN IMMEDIATE; DELETE FROM tag_rules; DELETE FROM media_marks; DELETE FROM media_origins; DELETE FROM manual_dates;",
            )?;
            let write_rows = (|| {
                for rule in &self.rules {
                    let parent = rule.parent.map_or("NULL".to_string(), |id| id.to_string());
                    let shortcut = rule
                        .shortcut
                        .as_deref()
                        .map(sql_text)
                        .transpose()?
                        .unwrap_or_else(|| "NULL".into());
                    let ignore = rule.ignore_short_media.map_or("NULL".to_string(), |value| {
                        if value { "1" } else { "0" }.into()
                    });
                    execute(
                        db,
                        &format!(
                            "INSERT INTO tag_rules VALUES ({}, '{}', {}, {}, {}, {}, {});",
                            rule.id,
                            rule.tree.code(),
                            parent,
                            sql_text(&rule.name)?,
                            shortcut,
                            rule.order,
                            ignore
                        ),
                    )?;
                }
                for (relative_path, mark) in &self.marks {
                    execute(
                        db,
                        &format!(
                            "INSERT INTO media_marks VALUES ({}, '{}', '{}');",
                            sql_text(&relative_path.to_string_lossy())?,
                            join_ids(&mark.category),
                            join_ids(&mark.shot)
                        ),
                    )?;
                }
                for (relative_path, original_stem) in &self.original_names {
                    execute(
                        db,
                        &format!(
                            "INSERT INTO media_origins VALUES ({}, {});",
                            sql_text(&relative_path.to_string_lossy())?,
                            sql_text(original_stem)?
                        ),
                    )?;
                }
                for (relative_path, date) in &self.manual_dates {
                    execute(
                        db,
                        &format!(
                            "INSERT INTO manual_dates VALUES ({}, {});",
                            sql_text(&relative_path.to_string_lossy())?,
                            sql_text(date)?
                        ),
                    )?;
                }
                Ok::<(), String>(())
            })();
            if let Err(error) = write_rows {
                let _ = execute(db, "ROLLBACK;");
                return Err(error);
            }
            execute(db, "COMMIT;")
        })
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let backup = path.with_extension("tags.bak");
        let temporary = path.with_extension("tags.tmp");
        let source = if path.exists() {
            path
        } else if backup.exists() {
            &backup
        } else if temporary.exists() {
            &temporary
        } else {
            return Ok(Self::default());
        };
        let data = fs::read_to_string(source).map_err(|e| format!("无法读取标签配置：{e}"))?;
        let mut store = Self::default();
        for (line_number, line) in data.lines().enumerate() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let parts: Vec<_> = line.split('\t').collect();
            let mut parse = || -> Result<(), String> {
                match parts.first().copied() {
                    Some("R") if parts.len() == 8 => {
                        let id = parts[1].parse::<u64>().map_err(|e| e.to_string())?;
                        let tree = match parts[2] {
                            "C" => TagTree::Category,
                            "S" => TagTree::Shot,
                            _ => return Err("标签树无效".into()),
                        };
                        let parent = if parts[3].is_empty() {
                            None
                        } else {
                            Some(parts[3].parse::<u64>().map_err(|e| e.to_string())?)
                        };
                        let name = decode(parts[4])?;
                        let shortcut = if parts[5].is_empty() {
                            None
                        } else {
                            Some(decode(parts[5])?)
                        };
                        let order = parts[6].parse::<u32>().map_err(|e| e.to_string())?;
                        let ignore_short_media = match parts[7] {
                            "" => None,
                            "1" => Some(true),
                            "0" => Some(false),
                            _ => return Err("极短规则无效".into()),
                        };
                        store.rules.push(TagRule {
                            id,
                            tree,
                            parent,
                            name,
                            shortcut,
                            order,
                            ignore_short_media,
                        });
                        store.next_id = store.next_id.max(id);
                    }
                    Some("M") if parts.len() == 4 => {
                        let path = PathBuf::from(decode(parts[1])?);
                        let category = parse_ids(parts[2])?;
                        let shot = parse_ids(parts[3])?;
                        store.marks.insert(path, TagMark { category, shot });
                    }
                    _ => return Err("记录格式无效".into()),
                }
                Ok(())
            };
            parse().map_err(|e| format!("标签配置第 {} 行：{e}", line_number + 1))?;
        }
        store.clear_reserved_shortcuts();
        store.validate()?;
        Ok(store)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut data = String::from("# Folder DIT tags v1\n");
        for rule in &self.rules {
            data.push_str(&format!(
                "R\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                rule.id,
                rule.tree.code(),
                rule.parent.map_or(String::new(), |id| id.to_string()),
                encode(&rule.name),
                rule.shortcut.as_deref().map(encode).unwrap_or_default(),
                rule.order,
                match rule.ignore_short_media {
                    None => "",
                    Some(true) => "1",
                    Some(false) => "0",
                }
            ));
        }
        let mut marks: Vec<_> = self.marks.iter().collect();
        marks.sort_by(|a, b| a.0.cmp(b.0));
        for (path, mark) in marks {
            data.push_str(&format!(
                "M\t{}\t{}\t{}\n",
                encode(&path.to_string_lossy()),
                join_ids(&mark.category),
                join_ids(&mark.shot)
            ));
        }
        let temporary = path.with_extension("tags.tmp");
        fs::write(&temporary, data).map_err(|e| format!("无法写入标签配置：{e}"))?;
        if !path.exists() {
            return fs::rename(&temporary, path).map_err(|e| format!("无法保存标签配置：{e}"));
        }
        let backup = path.with_extension("tags.bak");
        if backup.exists() {
            fs::remove_file(&backup).map_err(|e| format!("无法清理旧标签备份：{e}"))?;
        }
        fs::rename(path, &backup).map_err(|e| format!("无法备份标签配置：{e}"))?;
        if let Err(error) = fs::rename(&temporary, path) {
            let _ = fs::rename(&backup, path);
            return Err(format!("无法保存标签配置：{error}"));
        }
        let _ = fs::remove_file(backup);
        Ok(())
    }

    pub fn upsert(&mut self, mut rule: TagRule) -> Result<u64, String> {
        let mut next = self.clone();
        if rule.id == 0 {
            next.next_id += 1;
            rule.id = next.next_id;
            next.rules.push(rule.clone());
        } else if let Some(existing) = next.rules.iter_mut().find(|item| item.id == rule.id) {
            *existing = rule.clone();
        } else {
            return Err("标签不存在".into());
        }
        next.prune_invalid_marks();
        next.validate()?;
        *self = next;
        Ok(rule.id)
    }

    pub fn delete(&mut self, id: u64) -> Result<(), String> {
        if !self.rules.iter().any(|rule| rule.id == id) {
            return Err("标签不存在".into());
        }
        let mut removed = HashSet::from([id]);
        loop {
            let before = removed.len();
            for rule in &self.rules {
                if rule.parent.is_some_and(|parent| removed.contains(&parent)) {
                    removed.insert(rule.id);
                }
            }
            if removed.len() == before {
                break;
            }
        }
        self.rules.retain(|rule| !removed.contains(&rule.id));
        for mark in self.marks.values_mut() {
            mark.category.retain(|id| !removed.contains(id));
            mark.shot.retain(|id| !removed.contains(id));
        }
        Ok(())
    }

    pub fn apply(&mut self, media: &Path, id: u64) -> Result<(), String> {
        let rule = self
            .rules
            .iter()
            .find(|rule| rule.id == id)
            .ok_or("标签不存在")?;
        let ancestors = self.ancestors(id)?;
        let mark = self.marks.entry(media.to_path_buf()).or_default();
        let path = match rule.tree {
            TagTree::Category => &mut mark.category,
            TagTree::Shot => &mut mark.shot,
        };
        if !path.starts_with(&ancestors) {
            return Err(format!(
                "请先选择上级标签：{}",
                self.path_names(&ancestors).join(" / ")
            ));
        }
        *path = ancestors.into_iter().chain([id]).collect();
        Ok(())
    }

    pub fn clear(&mut self, media: &Path, tree: TagTree) {
        let mark = self.marks.entry(media.to_path_buf()).or_default();
        match tree {
            TagTree::Category => mark.category.clear(),
            TagTree::Shot => mark.shot.clear(),
        }
    }

    pub fn forget_media(&mut self, media: &Path) {
        self.marks.remove(media);
        self.original_names.remove(media);
        self.manual_dates.remove(media);
    }

    pub fn move_media_record(&mut self, old: &Path, new: PathBuf, original_stem: String) {
        if let Some(mark) = self.marks.remove(old) {
            self.marks.insert(new.clone(), mark);
        }
        self.original_names.remove(old);
        self.original_names.insert(new.clone(), original_stem);
        if let Some(date) = self.manual_dates.remove(old) {
            self.manual_dates.insert(new, date);
        }
    }

    pub fn relocate_media_record(&mut self, old: &Path, new: PathBuf) {
        if let Some(mark) = self.marks.remove(old) {
            self.marks.insert(new.clone(), mark);
        }
        if let Some(original_name) = self.original_names.remove(old) {
            self.original_names.insert(new.clone(), original_name);
        }
        if let Some(date) = self.manual_dates.remove(old) {
            self.manual_dates.insert(new, date);
        }
    }

    pub fn log_directory_operation(
        database: &Path,
        old_path: &Path,
        new_path: &Path,
        status: &str,
        error: Option<&str>,
    ) -> Result<i64, String> {
        with_database(database, |db| {
            execute(
                db,
                "CREATE TABLE IF NOT EXISTS directory_operations (id INTEGER PRIMARY KEY AUTOINCREMENT, old_path TEXT NOT NULL, new_path TEXT NOT NULL, status TEXT NOT NULL, error TEXT, updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);",
            )?;
            execute(
                db,
                &format!(
                    "INSERT INTO directory_operations (old_path, new_path, status, error) VALUES ({}, {}, {}, {});",
                    sql_text(&old_path.to_string_lossy())?,
                    sql_text(&new_path.to_string_lossy())?,
                    sql_text(status)?,
                    error
                        .map(sql_text)
                        .transpose()?
                        .unwrap_or_else(|| "NULL".into()),
                ),
            )?;
            let rows = query(db, "SELECT last_insert_rowid();")?;
            cell(rows.first().ok_or("无法读取目录整理日志编号")?, 0)?
                .parse::<i64>()
                .map_err(|error| error.to_string())
        })
    }

    pub fn update_directory_operation(
        database: &Path,
        id: i64,
        status: &str,
        error: Option<&str>,
    ) -> Result<(), String> {
        with_database(database, |db| {
            execute(
                db,
                "CREATE TABLE IF NOT EXISTS directory_operations (id INTEGER PRIMARY KEY AUTOINCREMENT, old_path TEXT NOT NULL, new_path TEXT NOT NULL, status TEXT NOT NULL, error TEXT, updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);",
            )?;
            execute(
                db,
                &format!(
                    "UPDATE directory_operations SET status = {}, error = {}, updated_at = CURRENT_TIMESTAMP WHERE id = {};",
                    sql_text(status)?,
                    error
                        .map(sql_text)
                        .transpose()?
                        .unwrap_or_else(|| "NULL".into()),
                    id,
                ),
            )
        })
    }

    pub fn clear_reserved_shortcuts(&mut self) -> bool {
        let mut changed = false;
        for rule in &mut self.rules {
            if rule.shortcut.as_deref().is_some_and(is_reserved_shortcut) {
                rule.shortcut = None;
                changed = true;
            }
        }
        changed
    }

    pub fn path_names(&self, ids: &[u64]) -> Vec<String> {
        ids.iter()
            .filter_map(|id| {
                self.rules
                    .iter()
                    .find(|r| r.id == *id)
                    .map(|r| r.name.clone())
            })
            .collect()
    }

    pub fn path_label(&self, media: &Path, tree: TagTree) -> String {
        let ids = self.marks.get(media).map(|mark| match tree {
            TagTree::Category => &mark.category,
            TagTree::Shot => &mark.shot,
        });
        ids.map(|ids| self.path_names(ids).join(" / "))
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| "未标记".into())
    }

    pub fn shortcut_target(&self, shortcut: &str) -> Option<u64> {
        self.rules
            .iter()
            .find(|rule| rule.shortcut.as_deref() == Some(shortcut))
            .map(|rule| rule.id)
    }

    fn ancestors(&self, id: u64) -> Result<Vec<u64>, String> {
        let mut ids = Vec::new();
        let mut current = self
            .rules
            .iter()
            .find(|rule| rule.id == id)
            .ok_or("标签不存在")?
            .parent;
        let mut seen = HashSet::new();
        while let Some(parent) = current {
            if !seen.insert(parent) {
                return Err("标签父子关系存在循环".into());
            }
            let rule = self
                .rules
                .iter()
                .find(|rule| rule.id == parent)
                .ok_or("父标签不存在")?;
            ids.push(parent);
            current = rule.parent;
        }
        ids.reverse();
        Ok(ids)
    }

    fn validate(&self) -> Result<(), String> {
        let mut ids = HashSet::new();
        let mut shortcuts = HashSet::new();
        for rule in &self.rules {
            if !ids.insert(rule.id) {
                return Err("标签 ID 重复".into());
            }
            if rule.name.trim().is_empty() {
                return Err("标签名称不能为空".into());
            }
            if let Some(shortcut) = &rule.shortcut {
                validate_shortcut(shortcut)?;
                if !shortcuts.insert(shortcut.clone()) {
                    return Err(format!("快捷键 {shortcut} 已被其他标签使用"));
                }
            }
            if let Some(parent) = rule.parent {
                if self
                    .rules
                    .iter()
                    .find(|item| item.id == parent)
                    .is_none_or(|item| item.tree != rule.tree)
                {
                    return Err("父标签必须属于同一标签树".into());
                }
            }
            self.ancestors(rule.id)?;
        }
        for mark in self.marks.values() {
            for (tree, path) in [
                (TagTree::Category, &mark.category),
                (TagTree::Shot, &mark.shot),
            ] {
                for (position, id) in path.iter().enumerate() {
                    let rule = self
                        .rules
                        .iter()
                        .find(|r| r.id == *id)
                        .ok_or("素材引用了不存在的标签")?;
                    if rule.tree != tree || self.ancestors(*id)? != path[..position] {
                        return Err("素材标签路径无效".into());
                    }
                }
            }
        }
        if self
            .manual_dates
            .values()
            .any(|date| !crate::file_ops::is_valid_manual_date(date))
        {
            return Err("手动日期必须是有效的 YYYYMMDD 日期".into());
        }
        Ok(())
    }

    fn prune_invalid_marks(&mut self) {
        let paths: Vec<_> = self.marks.keys().cloned().collect();
        for media in paths {
            if let Some(mark) = self.marks.get(&media).cloned() {
                let mut valid = mark;
                for (tree, ids) in [
                    (TagTree::Category, &mut valid.category),
                    (TagTree::Shot, &mut valid.shot),
                ] {
                    let mut prefix = Vec::new();
                    for id in ids.iter() {
                        let Some(rule) = self.rules.iter().find(|rule| rule.id == *id) else {
                            break;
                        };
                        if rule.tree != tree
                            || self.ancestors(*id).ok().as_deref() != Some(prefix.as_slice())
                        {
                            break;
                        }
                        prefix.push(*id);
                    }
                    *ids = prefix;
                }
                self.marks.insert(media, valid);
            }
        }
    }
}

fn with_database<T>(
    path: &Path,
    operation: impl FnOnce(*mut libsqlite3_sys::sqlite3) -> Result<T, String>,
) -> Result<T, String> {
    with_database_mode(path, true, operation)
}

fn with_database_mode<T>(
    path: &Path,
    writable: bool,
    operation: impl FnOnce(*mut libsqlite3_sys::sqlite3) -> Result<T, String>,
) -> Result<T, String> {
    let filename = CString::new(path.to_string_lossy().as_bytes())
        .map_err(|_| "数据库路径包含 NUL 字符".to_string())?;
    let mut db = std::ptr::null_mut();
    let status = unsafe {
        libsqlite3_sys::sqlite3_open_v2(
            filename.as_ptr(),
            &mut db,
            (if writable {
                libsqlite3_sys::SQLITE_OPEN_READWRITE | libsqlite3_sys::SQLITE_OPEN_CREATE
            } else {
                libsqlite3_sys::SQLITE_OPEN_READONLY
            }) | libsqlite3_sys::SQLITE_OPEN_FULLMUTEX,
            std::ptr::null(),
        )
    };
    if status != libsqlite3_sys::SQLITE_OK {
        let error = sqlite_error(db, "无法打开 SQLite 数据库");
        if !db.is_null() {
            unsafe {
                libsqlite3_sys::sqlite3_close(db);
            }
        }
        return Err(error);
    }
    let result = operation(db);
    let close_status = unsafe { libsqlite3_sys::sqlite3_close(db) };
    if close_status != libsqlite3_sys::SQLITE_OK && result.is_ok() {
        return Err("SQLite 数据库关闭失败".into());
    }
    result
}

fn execute(db: *mut libsqlite3_sys::sqlite3, sql: &str) -> Result<(), String> {
    let sql = CString::new(sql).map_err(|_| "SQLite 语句包含 NUL 字符".to_string())?;
    let mut error = std::ptr::null_mut();
    let status = unsafe {
        libsqlite3_sys::sqlite3_exec(db, sql.as_ptr(), None, std::ptr::null_mut(), &mut error)
    };
    if status == libsqlite3_sys::SQLITE_OK {
        return Ok(());
    }
    let message = if error.is_null() {
        sqlite_error(db, "SQLite 操作失败")
    } else {
        let text = unsafe { CStr::from_ptr(error) }
            .to_string_lossy()
            .into_owned();
        unsafe {
            libsqlite3_sys::sqlite3_free(error.cast());
        }
        text
    };
    Err(message)
}

unsafe extern "C" fn collect_rows(
    context: *mut c_void,
    columns: c_int,
    values: *mut *mut c_char,
    _names: *mut *mut c_char,
) -> c_int {
    let rows = unsafe { &mut *context.cast::<Vec<Vec<Option<String>>>>() };
    let values = unsafe { std::slice::from_raw_parts(values, columns as usize) };
    rows.push(
        values
            .iter()
            .map(|value| {
                if value.is_null() {
                    None
                } else {
                    Some(
                        unsafe { CStr::from_ptr(*value) }
                            .to_string_lossy()
                            .into_owned(),
                    )
                }
            })
            .collect(),
    );
    0
}

fn query(db: *mut libsqlite3_sys::sqlite3, sql: &str) -> Result<Vec<Vec<Option<String>>>, String> {
    let sql = CString::new(sql).map_err(|_| "SQLite 查询包含 NUL 字符".to_string())?;
    let mut rows = Vec::new();
    let mut error = std::ptr::null_mut();
    let status = unsafe {
        libsqlite3_sys::sqlite3_exec(
            db,
            sql.as_ptr(),
            Some(collect_rows),
            (&mut rows as *mut Vec<Vec<Option<String>>>).cast(),
            &mut error,
        )
    };
    if status == libsqlite3_sys::SQLITE_OK {
        return Ok(rows);
    }
    let message = if error.is_null() {
        sqlite_error(db, "SQLite 查询失败")
    } else {
        let text = unsafe { CStr::from_ptr(error) }
            .to_string_lossy()
            .into_owned();
        unsafe {
            libsqlite3_sys::sqlite3_free(error.cast());
        }
        text
    };
    Err(message)
}

fn sqlite_error(db: *mut libsqlite3_sys::sqlite3, fallback: &str) -> String {
    let error = unsafe { libsqlite3_sys::sqlite3_errmsg(db) };
    if error.is_null() {
        fallback.to_string()
    } else {
        unsafe { CStr::from_ptr(error) }
            .to_string_lossy()
            .into_owned()
    }
}

fn sql_text(text: &str) -> Result<String, String> {
    if text.contains('\0') {
        return Err("SQLite 文本字段包含 NUL 字符".into());
    }
    Ok(format!("'{}'", text.replace('\'', "''")))
}

fn cell(row: &[Option<String>], index: usize) -> Result<&str, String> {
    row.get(index)
        .and_then(Option::as_deref)
        .ok_or_else(|| "SQLite 必填字段为空".into())
}

fn optional_cell(row: &[Option<String>], index: usize) -> Option<&str> {
    row.get(index).and_then(Option::as_deref)
}

pub fn validate_shortcut(value: &str) -> Result<(), String> {
    let key = value.rsplit('+').next().unwrap_or("");
    let modifiers = value.split('+').collect::<Vec<_>>();
    if key.len() != 1
        || !key
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        || modifiers[..modifiers.len() - 1]
            .iter()
            .any(|part| !matches!(*part, "Ctrl" | "Alt" | "Shift" | "Cmd"))
        || modifiers[..modifiers.len() - 1]
            .iter()
            .collect::<HashSet<_>>()
            .len()
            != modifiers.len() - 1
    {
        return Err("快捷键格式应为 A、1、Ctrl+A、Shift+1 等".into());
    }
    if is_reserved_shortcut(value) {
        return Err("R 和 D 是重命名、移入回收站的保留快捷键".into());
    }
    Ok(())
}

fn is_reserved_shortcut(value: &str) -> bool {
    matches!(value, "R" | "D")
}

fn join_ids(ids: &[u64]) -> String {
    ids.iter().map(u64::to_string).collect::<Vec<_>>().join(",")
}
fn parse_ids(text: &str) -> Result<Vec<u64>, String> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    text.split(',')
        .map(|part| part.parse::<u64>().map_err(|e| e.to_string()))
        .collect()
}
fn encode(text: &str) -> String {
    text.as_bytes()
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect()
}
fn decode(text: &str) -> Result<String, String> {
    if text.len() % 2 != 0 {
        return Err("文本编码无效".into());
    }
    let bytes = (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).map_err(|e| e.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(name: &str, tree: TagTree, parent: Option<u64>, shortcut: &str) -> TagRule {
        TagRule {
            id: 0,
            tree,
            parent,
            name: name.into(),
            shortcut: Some(shortcut.into()),
            order: 0,
            ignore_short_media: None,
        }
    }

    #[test]
    fn shortcuts_and_paths_are_validated() {
        let mut store = TagStore::default();
        let parent = store
            .upsert(rule("A", TagTree::Category, None, "A"))
            .unwrap();
        let child = store
            .upsert(rule("B", TagTree::Category, Some(parent), "B"))
            .unwrap();
        assert!(
            store
                .upsert(rule("广角", TagTree::Shot, None, "B"))
                .is_err()
        );
        assert!(store.apply(Path::new("镜头.mov"), child).is_err());
        store.apply(Path::new("镜头.mov"), parent).unwrap();
        store.apply(Path::new("镜头.mov"), child).unwrap();
        assert_eq!(
            store.path_label(Path::new("镜头.mov"), TagTree::Category),
            "A / B"
        );
        store.apply(Path::new("镜头.mov"), parent).unwrap();
        assert_eq!(
            store.path_label(Path::new("镜头.mov"), TagTree::Category),
            "A"
        );
    }

    #[test]
    fn unicode_marks_round_trip() {
        let path = std::env::temp_dir().join(format!("folder-tag-{}.tsv", std::process::id()));
        let mut store = TagStore::default();
        let id = store
            .upsert(rule("广角", TagTree::Shot, None, "Ctrl+1"))
            .unwrap();
        store.apply(Path::new("运动员入场.mov"), id).unwrap();
        store.save(&path).unwrap();
        let loaded = TagStore::load(&path).unwrap();
        assert_eq!(
            loaded.path_label(Path::new("运动员入场.mov"), TagTree::Shot),
            "广角"
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn moving_parent_prunes_obsolete_media_path() {
        let mut store = TagStore::default();
        let first = store
            .upsert(rule("A", TagTree::Category, None, "A"))
            .unwrap();
        let second = store
            .upsert(rule("B", TagTree::Category, None, "B"))
            .unwrap();
        let child = store
            .upsert(rule("C", TagTree::Category, Some(first), "C"))
            .unwrap();
        let media = Path::new("镜头.mov");
        store.apply(media, first).unwrap();
        store.apply(media, child).unwrap();
        let mut moved = store
            .rules
            .iter()
            .find(|rule| rule.id == child)
            .unwrap()
            .clone();
        moved.parent = Some(second);
        store.upsert(moved).unwrap();
        assert_eq!(store.path_label(media, TagTree::Category), "A");
    }
}
