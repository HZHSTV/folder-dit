use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString};
use std::fs;
use std::os::raw::{c_char, c_int, c_void};
use std::path::{Path, PathBuf};

pub const MAX_TAG_NAME_BYTES: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TagTree {
    Category,
    Shot,
    Dimension(u64),
}

impl TagTree {
    fn code(self) -> String {
        match self {
            Self::Category => "C".into(),
            Self::Shot => "S".into(),
            Self::Dimension(id) => format!("D{id}"),
        }
    }

    pub fn key(self) -> String {
        match self {
            Self::Category => "category".into(),
            Self::Shot => "shot".into(),
            Self::Dimension(id) => format!("dimension:{id}"),
        }
    }
}

impl serde::Serialize for TagTree {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.key())
    }
}
impl<'de> serde::Deserialize<'de> for TagTree {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = <String as serde::Deserialize>::deserialize(deserializer)?;
        match value.as_str() {
            "category" => Ok(Self::Category),
            "shot" => Ok(Self::Shot),
            _ => value
                .strip_prefix("dimension:")
                .and_then(|id| id.parse::<u64>().ok())
                .filter(|id| *id > 0 && *id <= 9_007_199_254_740_991)
                .map(Self::Dimension)
                .ok_or_else(|| serde::de::Error::custom("Invalid dimension ID")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TagDimension {
    pub id: TagTree,
    pub name: String,
    pub order: u32,
}

fn default_dimensions() -> Vec<TagDimension> {
    vec![
        TagDimension {
            id: TagTree::Category,
            name: "Category".into(),
            order: 0,
        },
        TagDimension {
            id: TagTree::Shot,
            name: "Shot".into(),
            order: 1,
        },
    ]
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TagRule {
    pub id: u64,
    pub tree: TagTree,
    pub parent: Option<u64>,
    pub name: String,
    pub shortcut: Option<String>,
    pub order: u32,
    pub ignore_short_media: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TagMark {
    pub category: Vec<u64>,
    pub shot: Vec<u64>,
    #[serde(default)]
    pub dimensions: HashMap<u64, Vec<u64>>,
}

impl TagMark {
    pub fn path(&self, dimension: TagTree) -> &[u64] {
        match dimension {
            TagTree::Category => &self.category,
            TagTree::Shot => &self.shot,
            TagTree::Dimension(id) => self.dimensions.get(&id).map(Vec::as_slice).unwrap_or(&[]),
        }
    }
    pub fn path_mut(&mut self, dimension: TagTree) -> &mut Vec<u64> {
        match dimension {
            TagTree::Category => &mut self.category,
            TagTree::Shot => &mut self.shot,
            TagTree::Dimension(id) => self.dimensions.entry(id).or_default(),
        }
    }
    pub fn paths(&self) -> Vec<(TagTree, &[u64])> {
        let mut paths = vec![
            (TagTree::Category, self.category.as_slice()),
            (TagTree::Shot, self.shot.as_slice()),
        ];
        paths.extend(
            self.dimensions
                .iter()
                .map(|(id, path)| (TagTree::Dimension(*id), path.as_slice())),
        );
        paths
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MediaRecord {
    pub id: Option<i64>,
    pub size_bytes: Option<u64>,
    pub first_chunk_sha256: Option<String>,
    pub hashed_bytes: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct TagStore {
    pub dimensions: Vec<TagDimension>,
    pub rules: Vec<TagRule>,
    pub marks: HashMap<PathBuf, TagMark>,
    pub original_names: HashMap<PathBuf, String>,
    pub manual_dates: HashMap<PathBuf, String>,
    pub display_labels: HashMap<PathBuf, String>,
    pub media_records: HashMap<PathBuf, MediaRecord>,
    database_origin: Option<PathBuf>,
    forgotten_media: HashMap<PathBuf, Option<i64>>,
    next_id: u64,
    graph: Option<std::sync::Arc<graph::GraphDatabase>>,
    graph_revision: Option<i64>,
    history: Vec<Vec<Option<String>>>,
}

impl Default for TagStore {
    fn default() -> Self {
        Self {
            dimensions: default_dimensions(),
            rules: Vec::new(),
            marks: HashMap::new(),
            original_names: HashMap::new(),
            manual_dates: HashMap::new(),
            display_labels: HashMap::new(),
            media_records: HashMap::new(),
            database_origin: None,
            forgotten_media: HashMap::new(),
            next_id: 0,
            graph: None,
            graph_revision: None,
            history: Vec::new(),
        }
    }
}

#[path = "tagging_graph.rs"]
mod graph;

impl TagStore {
    pub fn load_project(path: &Path) -> Result<Self, String> {
        graph::load(path, false)
    }
    pub fn load_project_readonly(path: &Path) -> Result<Self, String> {
        use std::io::Read;
        let mut header = [0u8; 16];
        let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
        let size = file.read(&mut header).map_err(|e| e.to_string())?;
        if size == 16 && &header == b"SQLite format 3\0" {
            Self::load_sqlite_readonly(path)
        } else {
            graph::load(path, true)
        }
    }
    pub fn save_project(&self, path: &Path) -> Result<(), String> {
        graph::save(self, path).map(|_| ())
    }
    pub fn save_project_refresh(&mut self, path: &Path) -> Result<(), String> {
        *self = graph::save(self, path)?;
        Ok(())
    }

    pub fn export_project(&self, destination: &Path) -> Result<(), String> {
        if destination.exists() {
            return Err("Destination already exists".into());
        }
        let mut source = self.clone();
        if self.graph.is_some() {
            let current = graph::load(
                self.database_origin
                    .as_deref()
                    .ok_or("Missing graph origin")?,
                true,
            )?;
            if current.graph_revision != self.graph_revision {
                return Err("Project metadata changed; reload before exporting".into());
            }
            // Operation completion updates history independently of tag edits.
            source.history = current.history;
        }
        let directory = destination.parent().ok_or("Invalid destination")?;
        let staging = tempfile::Builder::new()
            .prefix(".graph-export-")
            .tempdir_in(directory)
            .map_err(|e| e.to_string())?;
        let staged = staging.path().join("project.lbug");
        source.save_project(&staged)?;
        {
            let verified = Self::load_project_readonly(&staged)?;
            source.verify_migration(&verified)?;
        }
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&staged)
            .and_then(|f| f.sync_all())
            .map_err(|e| e.to_string())?;
        crate::file_ops::publish_file_without_overwrite(&staged, destination)
            .map_err(|e| e.to_string())
    }

    pub(crate) fn verify_migration(&self, other: &Self) -> Result<(), String> {
        let mut left_rules = self.rules.clone();
        left_rules.sort_by_key(|r| r.id);
        let mut right_rules = other.rules.clone();
        right_rules.sort_by_key(|r| r.id);
        let marks_equal = self.marks.iter().all(|(path, mark)| {
            other.marks.get(path).is_some_and(|other| {
                self.dimensions
                    .iter()
                    .all(|d| mark.path(d.id) == other.path(d.id))
            })
        });
        if self.dimensions != other.dimensions
            || left_rules != right_rules
            || !marks_equal
            || self.original_names != other.original_names
            || self.manual_dates != other.manual_dates
            || self.display_labels != other.display_labels
            || self.history != other.history
        {
            return Err("Migrated graph does not match the source metadata".into());
        }
        for (path, record) in &self.media_records {
            let mut migrated = other
                .media_records
                .get(path)
                .ok_or("Migrated media is missing")?
                .clone();
            if record.id.is_none() {
                migrated.id = None;
            }
            if *record != migrated {
                return Err("Migrated media identity does not match".into());
            }
        }
        Ok(())
    }

    pub fn upsert_dimension(&mut self, mut dimension: TagDimension) -> Result<TagTree, String> {
        dimension.name = dimension.name.trim().into();
        if dimension.name.is_empty()
            || dimension.name.len() > 128
            || dimension.name.chars().any(char::is_control)
        {
            return Err("维度名称不能为空或超过 128 字节".into());
        }
        let mut next = self.clone();
        if dimension.id == TagTree::Dimension(0) {
            if next.dimensions.len() >= 64 {
                return Err("最多支持 64 个维度".into());
            }
            let id = next
                .dimensions
                .iter()
                .filter_map(|d| match d.id {
                    TagTree::Dimension(id) => Some(id),
                    _ => None,
                })
                .max()
                .unwrap_or(0)
                .checked_add(1)
                .filter(|id| *id <= 9_007_199_254_740_991)
                .ok_or("Dimension IDs exhausted")?;
            dimension.id = TagTree::Dimension(id);
            next.dimensions.push(dimension.clone());
        } else {
            *next
                .dimensions
                .iter_mut()
                .find(|d| d.id == dimension.id)
                .ok_or("维度不存在")? = dimension.clone();
        }
        next.dimensions.sort_by_key(|d| (d.order, d.id));
        next.validate()?;
        *self = next;
        Ok(dimension.id)
    }

    pub fn shortcut_target_in(&self, dimension: TagTree, shortcut: &str) -> Option<u64> {
        self.rules
            .iter()
            .find(|rule| rule.tree == dimension && rule.shortcut.as_deref() == Some(shortcut))
            .map(|rule| rule.id)
    }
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
        let mut store = with_database_mode(path, initialize_schema, |db| {
            sqlite_schema::load(db, initialize_schema)
        })?;
        store.database_origin = Some(database_identity(path)?);
        Ok(store)
    }

    pub fn save_sqlite(&self, path: &Path) -> Result<(), String> {
        self.save_sqlite_result(path).map(|_| ())
    }

    pub fn save_sqlite_refresh(&mut self, path: &Path) -> Result<(), String> {
        *self = self.save_sqlite_result(path)?;
        Ok(())
    }

    fn save_sqlite_result(&self, path: &Path) -> Result<Self, String> {
        self.validate()?;
        if self.dimensions != default_dimensions()
            || self
                .rules
                .iter()
                .any(|r| matches!(r.tree, TagTree::Dimension(_)))
        {
            return Err("自定义维度需要 LadybugDB 格式，请导出 .lbug 数据库".into());
        }
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent).map_err(|e| format!("无法创建数据库目录：{e}"))?;
        }
        let target = database_identity(path)?;
        let trust_ids = self.database_origin.as_ref() == Some(&target);
        let mut stored = with_database(path, |db| sqlite_schema::save(db, self, trust_ids))?;
        stored.database_origin = Some(target);
        Ok(stored)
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
                        store.marks.insert(
                            path,
                            TagMark {
                                category,
                                shot,
                                ..TagMark::default()
                            },
                        );
                    }
                    Some("F") if parts.len() == 5 => {
                        let number = |value: &str| -> Result<Option<u64>, String> {
                            if value.is_empty() {
                                Ok(None)
                            } else {
                                value.parse::<u64>().map(Some).map_err(|e| e.to_string())
                            }
                        };
                        store.media_records.insert(
                            PathBuf::from(decode(parts[1])?),
                            MediaRecord {
                                id: None,
                                size_bytes: number(parts[2])?,
                                first_chunk_sha256: if parts[3].is_empty() {
                                    None
                                } else {
                                    Some(parts[3].to_owned())
                                },
                                hashed_bytes: number(parts[4])?,
                            },
                        );
                    }
                    Some("L") if parts.len() == 3 => {
                        store
                            .display_labels
                            .insert(PathBuf::from(decode(parts[1])?), decode(parts[2])?);
                    }
                    _ => return Err("记录格式无效".into()),
                }
                Ok(())
            };
            parse().map_err(|e| format!("标签配置第 {} 行：{e}", line_number + 1))?;
        }
        store.validate()?;
        Ok(store)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        if self.dimensions != default_dimensions()
            || self
                .rules
                .iter()
                .any(|r| matches!(r.tree, TagTree::Dimension(_)))
        {
            return Err("自定义维度需要 LadybugDB 格式，请导出 .lbug 数据库".into());
        }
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
        let mut labels: Vec<_> = self.display_labels.iter().collect();
        labels.sort_by(|a, b| a.0.cmp(b.0));
        for (path, label) in labels {
            data.push_str(&format!(
                "L\t{}\t{}\n",
                encode(path.to_str().ok_or("素材路径不是有效的 UTF-8 文本")?),
                encode(label)
            ));
        }
        let mut records: Vec<_> = self.media_records.iter().collect();
        records.sort_by(|a, b| a.0.cmp(b.0));
        for (path, record) in records {
            data.push_str(&format!(
                "F\t{}\t{}\t{}\t{}\n",
                encode(path.to_str().ok_or("素材路径不是有效的 UTF-8 文本")?),
                record.size_bytes.map(|n| n.to_string()).unwrap_or_default(),
                record.first_chunk_sha256.as_deref().unwrap_or(""),
                record
                    .hashed_bytes
                    .map(|n| n.to_string())
                    .unwrap_or_default()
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
        rule.name = rule.name.trim().to_owned();
        if rule.name.len() > MAX_TAG_NAME_BYTES {
            return Err("标签名称不能超过 512 个 UTF-8 字节".into());
        }
        if self.rules.iter().any(|existing| {
            existing.id != rule.id
                && existing.tree == rule.tree
                && existing.parent == rule.parent
                && tag_name_key(&existing.name) == tag_name_key(&rule.name)
        }) {
            return Err("同一上级下已存在同名标签，请选择已有标签或合并重复标签".into());
        }
        let mut next = self.clone();
        if rule.id == 0 {
            next.next_id = next
                .next_id
                .max(next.rules.iter().map(|rule| rule.id).max().unwrap_or(0))
                .checked_add(1)
                .ok_or("标签 ID 已耗尽")?;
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
            for path in mark.dimensions.values_mut() {
                path.retain(|id| !removed.contains(id));
            }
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
        let path = mark.path_mut(rule.tree);
        *path = ancestors.into_iter().chain([id]).collect();
        Ok(())
    }

    pub fn clear(&mut self, media: &Path, tree: TagTree) {
        let mark = self.marks.entry(media.to_path_buf()).or_default();
        mark.path_mut(tree).clear();
    }

    pub fn forget_media(&mut self, media: &Path) {
        self.marks.remove(media);
        self.original_names.remove(media);
        self.manual_dates.remove(media);
        self.display_labels.remove(media);
        let id = self
            .media_records
            .remove(media)
            .and_then(|record| record.id);
        self.forgotten_media.insert(media.to_path_buf(), id);
    }

    pub fn display_label(&self, media: &Path) -> Option<&str> {
        self.display_labels.get(media).map(String::as_str)
    }

    pub fn move_media_record(&mut self, old: &Path, new: PathBuf, original_stem: String) {
        if let Some(mark) = self.marks.remove(old) {
            self.marks.insert(new.clone(), mark);
        }
        self.original_names.remove(old);
        self.original_names.insert(new.clone(), original_stem);
        if let Some(record) = self.media_records.remove(old) {
            self.media_records.insert(new.clone(), record);
        }
        if let Some(label) = self.display_labels.remove(old) {
            self.display_labels.insert(new.clone(), label);
        }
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
        if let Some(record) = self.media_records.remove(old) {
            self.media_records.insert(new.clone(), record);
        }
        if let Some(label) = self.display_labels.remove(old) {
            self.display_labels.insert(new.clone(), label);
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
        if database.extension().is_some_and(|ext| ext == "lbug") {
            return graph::log_operation(database, old_path, new_path, status, error);
        }
        with_database(database, |db| {
            sqlite_schema::log_operation(db, old_path, new_path, status, error)
        })
    }

    pub fn update_directory_operation(
        database: &Path,
        id: i64,
        status: &str,
        error: Option<&str>,
    ) -> Result<(), String> {
        if database.extension().is_some_and(|ext| ext == "lbug") {
            return graph::update_operation(database, id, status, error);
        }
        with_database(database, |db| {
            sqlite_schema::update_operation(db, id, status, error)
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
        let ids = self.marks.get(media).map(|mark| mark.path(tree));
        ids.map(|ids| self.path_names(ids).join(" / "))
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| "未标记".into())
    }

    pub fn shortcut_target(&self, shortcut: &str) -> Option<u64> {
        let mut matches = self
            .rules
            .iter()
            .filter(|rule| rule.shortcut.as_deref() == Some(shortcut));
        let id = matches.next()?.id;
        // Older clients omit the active dimension. Never guess when a letter
        // has deliberately been reused in several dimensions.
        matches.next().is_none().then_some(id)
    }

    pub fn shortcut_targets(&self, shortcut: &str) -> Vec<u64> {
        self.rules
            .iter()
            .filter(|rule| rule.shortcut.as_deref() == Some(shortcut))
            .map(|rule| rule.id)
            .collect()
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
        sqlite_schema::validate_media(self)?;
        if self.dimensions.len() > 64 {
            return Err("最多支持 64 个维度".into());
        }
        let mut dimension_ids = HashSet::new();
        let mut dimension_names = HashSet::new();
        for dimension in &self.dimensions {
            if matches!(dimension.id, TagTree::Dimension(id) if id == 0 || id > 9_007_199_254_740_991)
                || !dimension_ids.insert(dimension.id)
                || dimension.name.trim().is_empty()
                || dimension.name.len() > 128
                || dimension.name.chars().any(char::is_control)
                || !dimension_names.insert(tag_name_key(&dimension.name))
            {
                return Err("维度名称或 ID 无效、重复".into());
            }
        }
        let mut ids = HashSet::new();
        let mut shortcuts = HashSet::new();
        for rule in &self.rules {
            if rule.id == 0
                || rule.id > 9_007_199_254_740_991
                || !dimension_ids.contains(&rule.tree)
                || !ids.insert(rule.id)
            {
                return Err("标签 ID 重复".into());
            }
            if rule.name.trim().is_empty() {
                return Err("标签名称不能为空".into());
            }
            if let Some(shortcut) = &rule.shortcut {
                validate_shortcut(shortcut)?;
                if !shortcuts.insert((rule.tree, shortcut.clone())) {
                    return Err(format!("快捷键 {shortcut} 已被其他标签使用"));
                }
            }
            if let Some(parent) = rule.parent
                && self
                    .rules
                    .iter()
                    .find(|item| item.id == parent)
                    .is_none_or(|item| item.tree != rule.tree)
            {
                return Err("父标签必须属于同一标签树".into());
            }
            self.ancestors(rule.id)?;
        }
        for mark in self.marks.values() {
            for (tree, path) in mark.paths() {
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
        if self
            .display_labels
            .values()
            .any(|label| label.trim().is_empty() || label.contains('\0'))
        {
            return Err("素材显示名称不能为空或包含 NUL 字符".into());
        }
        Ok(())
    }

    fn prune_invalid_marks(&mut self) {
        let paths: Vec<_> = self.marks.keys().cloned().collect();
        for media in paths {
            if let Some(mark) = self.marks.get(&media).cloned() {
                let mut valid = mark;
                for dimension in &self.dimensions {
                    let tree = dimension.id;
                    let ids = valid.path_mut(tree);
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

/// Names are unique among siblings in each tree. Legacy duplicates remain
/// readable so users can explicitly merge them without losing assignments.
pub fn tag_name_key(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

impl TagStore {
    pub fn rules_revision(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut rules: Vec<_> = self.rules.iter().collect();
        rules.sort_by_key(|rule| rule.id);
        Sha256::digest(
            serde_json::to_vec(&(&self.dimensions, &rules)).expect("tag rules serialize"),
        )
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
    }

    /// Keep the oldest sibling's ID/settings, reparent children, and remap all
    /// assignments. Newly colliding children are merged in the next pass.
    pub fn merge_duplicate_rules(&mut self) -> Result<usize, String> {
        self.validate()?;
        let mut next = self.clone();
        let mut count = 0;
        loop {
            let mut seen = HashMap::new();
            let mut rules: Vec<_> = next.rules.iter().collect();
            rules.sort_by_key(|rule| rule.id);
            let duplicate = rules.into_iter().find_map(|rule| {
                let key = (rule.tree, rule.parent, tag_name_key(&rule.name));
                if let Some(&keep) = seen.get(&key) {
                    Some((rule.id, keep))
                } else {
                    seen.insert(key, rule.id);
                    None
                }
            });
            let Some((remove, keep)) = duplicate else {
                break;
            };
            next.rules.retain(|rule| rule.id != remove);
            for rule in &mut next.rules {
                if rule.parent == Some(remove) {
                    rule.parent = Some(keep);
                }
            }
            for mark in next.marks.values_mut() {
                for id in mark
                    .category
                    .iter_mut()
                    .chain(&mut mark.shot)
                    .chain(mark.dimensions.values_mut().flatten())
                {
                    if *id == remove {
                        *id = keep;
                    }
                }
            }
            count += 1;
        }
        next.validate()?;
        *self = next;
        Ok(count)
    }

    /// Match portable trees by sibling names, never foreign IDs. Restore rule
    /// settings while preserving local IDs, extra tags and all media metadata.
    pub fn import_dimensions(
        &mut self,
        dimensions: &[TagDimension],
        rules: &[TagRule],
    ) -> Result<usize, String> {
        let source = Self {
            dimensions: dimensions.to_vec(),
            rules: rules.to_vec(),
            ..Self::default()
        };
        source.validate()?;
        let mut next = self.clone();
        let mut mapping = HashMap::new();
        for dimension in dimensions {
            let id = if let Some(local) = next
                .dimensions
                .iter_mut()
                .find(|d| tag_name_key(&d.name) == tag_name_key(&dimension.name))
            {
                local.order = dimension.order;
                local.id
            } else {
                next.upsert_dimension(TagDimension {
                    id: TagTree::Dimension(0),
                    name: dimension.name.clone(),
                    order: dimension.order,
                })?
            };
            mapping.insert(dimension.id, id);
        }
        next.dimensions
            .sort_by_key(|dimension| (dimension.order, dimension.id));
        let mapped: Vec<_> = rules
            .iter()
            .map(|rule| {
                let mut rule = rule.clone();
                rule.tree = mapping[&rule.tree];
                rule
            })
            .collect();
        let count = next.import_rules(&mapped)?;
        *self = next;
        Ok(count)
    }

    pub fn import_rules(&mut self, rules: &[TagRule]) -> Result<usize, String> {
        if rules
            .iter()
            .any(|r| r.shortcut.as_deref().is_some_and(is_reserved_shortcut))
        {
            return Err("Ctrl/Command+R/D/I/O are application commands".into());
        }
        if rules.len() > 4096
            || rules.iter().any(|rule| {
                rule.id == 0
                    || rule.id > 9_007_199_254_740_991
                    || rule.name.len() > MAX_TAG_NAME_BYTES
                    || rule.name.chars().any(char::is_control)
                    || rule.shortcut.as_ref().is_some_and(|key| key.len() > 32)
            })
        {
            return Err("预设标签规则无效".into());
        }
        let parents: HashMap<_, _> = rules.iter().map(|rule| (rule.id, rule.parent)).collect();
        for rule in rules {
            let mut parent = rule.parent;
            for _ in 0..64 {
                let Some(id) = parent else { break };
                parent = *parents.get(&id).ok_or("预设标签层级无效")?;
            }
            if parent.is_some() {
                return Err("预设标签层级无效".into());
            }
        }
        let mut imported = Self {
            rules: rules.to_vec(),
            dimensions: self.dimensions.clone(),
            ..Self::default()
        };
        imported.validate()?;
        if imported.merge_duplicate_rules()? != 0 {
            return Err("预设包含重复标签，请先合并再导出".into());
        }
        let mut next = self.clone();
        let mut mapping = HashMap::new();
        let mut pending: Vec<_> = rules.iter().collect();
        let mut added = 0;
        while !pending.is_empty() {
            let before = pending.len();
            let mut deferred = Vec::new();
            for rule in pending {
                if rule.parent.is_some_and(|id| !mapping.contains_key(&id)) {
                    deferred.push(rule);
                    continue;
                }
                let parent = rule.parent.map(|id| mapping[&id]);
                let matches: Vec<_> = next
                    .rules
                    .iter()
                    .filter(|existing| {
                        existing.tree == rule.tree
                            && existing.parent == parent
                            && tag_name_key(&existing.name) == tag_name_key(&rule.name)
                    })
                    .collect();
                if matches.len() > 1 {
                    return Err("请先合并项目中的重复标签，再导入预设".into());
                }
                let id = if let Some(existing) = matches.first() {
                    existing.id
                } else {
                    let mut new = rule.clone();
                    new.id = 0;
                    new.parent = parent;
                    // Assign shortcuts together after matching the whole tree,
                    // so restoring a preset can safely swap two bindings.
                    new.shortcut = None;
                    added += 1;
                    next.upsert(new)?
                };
                mapping.insert(rule.id, id);
            }
            if deferred.len() == before {
                return Err("预设标签层级无效".into());
            }
            pending = deferred;
        }
        for rule in rules {
            let local = next
                .rules
                .iter_mut()
                .find(|local| local.id == mapping[&rule.id])
                .unwrap();
            local.name = rule.name.trim().to_owned();
            local.shortcut = rule.shortcut.clone();
            local.order = rule.order;
            local.ignore_short_media = rule.ignore_short_media;
        }
        let mut shortcuts = HashSet::new();
        if next
            .rules
            .iter()
            .filter_map(|rule| rule.shortcut.as_ref().map(|key| (rule.tree, key)))
            .any(|key| !shortcuts.insert(key))
        {
            return Err("预设快捷键与项目已有标签冲突，请先修改快捷键".into());
        }
        next.validate()?;
        *self = next;
        Ok(added)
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
    let filename = CString::new(
        path.to_str()
            .ok_or("数据库路径不是有效的 UTF-8 文本")?
            .as_bytes(),
    )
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
    let result = execute(db, "PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;")
        .and_then(|()| operation(db));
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
    let parts = value.split('+').collect::<Vec<_>>();
    let modifiers = ["Ctrl", "Alt", "Shift", "Cmd"];
    let mut first_key = 0;
    while first_key < parts.len() && modifiers.contains(&parts[first_key]) {
        first_key += 1;
    }
    let keys = &parts[first_key..];
    if value.len() > 32
        || parts[..first_key].iter().collect::<HashSet<_>>().len() != first_key
        || keys.is_empty()
        || keys.iter().any(|key| {
            key.len() != 1
                || !key
                    .bytes()
                    .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        })
        || keys.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err("快捷键格式应为 A、A+B、Ctrl+A 或 Ctrl+Shift+A+B 等".into());
    }
    Ok(())
}

pub fn shortcut_is_chord_prefix(candidate: &str, configured: &str) -> bool {
    fn parts(value: &str) -> (String, Vec<&str>) {
        let tokens = value.split('+').collect::<Vec<_>>();
        let first = tokens
            .iter()
            .position(|token| {
                token.len() == 1
                    && token
                        .bytes()
                        .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
            })
            .unwrap_or(tokens.len());
        (tokens[..first].join("+"), tokens[first..].to_vec())
    }
    let (candidate_modifiers, candidate_keys) = parts(candidate);
    let (configured_modifiers, configured_keys) = parts(configured);
    candidate_modifiers == configured_modifiers
        && candidate_keys.len() < configured_keys.len()
        && candidate_keys
            .iter()
            .all(|key| configured_keys.contains(key))
}

pub fn is_reserved_shortcut(value: &str) -> bool {
    matches!(
        value,
        "Ctrl+R" | "Cmd+R" | "Ctrl+D" | "Cmd+D" | "Ctrl+I" | "Cmd+I" | "Ctrl+O" | "Cmd+O"
    )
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
    if !text.len().is_multiple_of(2) {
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
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let directory = std::env::temp_dir().join(format!(
                "folder-labels-{}-{unique}-{}",
                std::process::id(),
                NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&directory).unwrap();
            Self(directory)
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
        for valid in ["A+B", "1+A", "Ctrl+Shift+A+B", "A+B+C+D"] {
            assert!(validate_shortcut(valid).is_ok(), "{valid}");
        }
        for invalid in [
            "B+A",
            "A+A",
            "A+B+C+D+E+F+G+H+I+J+K+L+M+N+O+P+Q",
            "Ctrl+Ctrl+A+B",
        ] {
            assert!(validate_shortcut(invalid).is_err(), "{invalid}");
        }
        assert!(shortcut_is_chord_prefix("B", "A+B"));
        assert!(shortcut_is_chord_prefix("Ctrl+B", "Ctrl+A+B"));
        assert!(!shortcut_is_chord_prefix("Alt+B", "Ctrl+A+B"));
        let mut store = TagStore::default();
        let parent = store
            .upsert(rule("A", TagTree::Category, None, "A"))
            .unwrap();
        let child = store
            .upsert(rule("B", TagTree::Category, Some(parent), "B"))
            .unwrap();
        assert!(store.upsert(rule("广角", TagTree::Shot, None, "B")).is_ok());
        assert!(
            store
                .upsert(rule("Duplicate", TagTree::Category, None, "B"))
                .is_err()
        );
        store.apply(Path::new("镜头.mov"), child).unwrap();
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
        store
            .display_labels
            .insert("运动员入场.mov".into(), "开场镜头 — 运动员.mov".into());
        store.save(&path).unwrap();
        let loaded = TagStore::load(&path).unwrap();
        assert_eq!(
            loaded.path_label(Path::new("运动员入场.mov"), TagTree::Shot),
            "广角"
        );
        assert_eq!(
            loaded.display_label(Path::new("运动员入场.mov")),
            Some("开场镜头 — 运动员.mov")
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn unicode_display_labels_roundtrip_sqlite() {
        let fixture = Fixture::new();
        let media = PathBuf::from("采访/O'Brien 原片.mov");
        let mut store = TagStore::default();
        let id = store
            .upsert(rule("采访", TagTree::Category, None, "A"))
            .unwrap();
        store.apply(&media, id).unwrap();
        store
            .original_names
            .insert(media.clone(), "O'Brien 原片".into());
        store.manual_dates.insert(media.clone(), "20261014".into());
        store
            .display_labels
            .insert(media.clone(), "嘉宾 O'Brien — 特写.mov".into());
        store.save_sqlite(&fixture.database()).unwrap();
        for loaded in [
            TagStore::load_sqlite(&fixture.database()).unwrap(),
            TagStore::load_sqlite_readonly(&fixture.database()).unwrap(),
        ] {
            assert_eq!(
                loaded.display_label(&media),
                Some("嘉宾 O'Brien — 特写.mov")
            );
            assert_eq!(loaded.display_labels, store.display_labels);
            assert_eq!(loaded.marks, store.marks);
            assert_eq!(loaded.original_names, store.original_names);
            assert_eq!(loaded.manual_dates, store.manual_dates);
        }
    }

    #[test]
    fn legacy_database_readonly_load_does_not_add_label_table() {
        let fixture = Fixture::new();
        let path = fixture.database();
        let mut original = TagStore::default();
        original
            .marks
            .insert("existing.mov".into(), TagMark::default());
        with_database(&path, |db| execute(db,
            "CREATE TABLE tag_rules(id INTEGER PRIMARY KEY,tree TEXT,parent_id INTEGER,name TEXT,shortcut TEXT,sort_order INTEGER,ignore_short_media INTEGER);
            CREATE TABLE media_marks(relative_path TEXT PRIMARY KEY,category_path TEXT,shot_path TEXT);
            CREATE TABLE media_origins(relative_path TEXT PRIMARY KEY,original_stem TEXT);
            CREATE TABLE manual_dates(relative_path TEXT PRIMARY KEY,date TEXT);
            INSERT INTO media_marks VALUES('existing.mov','','');"
        )).unwrap();
        let before = fs::read(&path).unwrap();
        let loaded = TagStore::load_sqlite_readonly(&path).unwrap();
        assert!(loaded.display_labels.is_empty());
        assert_eq!(loaded.marks, original.marks);
        assert_eq!(fs::read(&path).unwrap(), before);
        with_database_mode(&path, false, |db| {
            assert!(
                query(
                    db,
                    "SELECT name FROM sqlite_master WHERE name='media_labels'"
                )?
                .is_empty()
            );
            Ok(())
        })
        .unwrap();
        let upgraded = TagStore::load_sqlite(&path).unwrap();
        assert!(upgraded.display_labels.is_empty());
        with_database_mode(&path, false, |db| {
            assert_eq!(
                query(
                    db,
                    "SELECT name FROM sqlite_master WHERE name='media_labels'"
                )?
                .len(),
                1
            );
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn failed_label_insert_rolls_back_all_saved_tag_data() {
        let fixture = Fixture::new();
        let path = fixture.database();
        let media = PathBuf::from("original.mov");
        let mut original = TagStore::default();
        let id = original
            .upsert(rule("原标签", TagTree::Category, None, "A"))
            .unwrap();
        original.apply(&media, id).unwrap();
        original
            .display_labels
            .insert(media.clone(), "原显示名称.mov".into());
        original.save_sqlite(&path).unwrap();
        with_database(&path, |db| execute(db,
            "CREATE TRIGGER reject_label_insert BEFORE INSERT ON media_labels BEGIN SELECT RAISE(ABORT, 'fixture label failure'); END;"
        )).unwrap();
        let mut changed = original.clone();
        changed.rules[0].name = "新标签".into();
        changed.marks.clear();
        changed
            .display_labels
            .insert(media, "新显示名称.mov".into());
        let error = changed.save_sqlite(&path).unwrap_err();
        assert!(error.contains("fixture label failure"));
        let loaded = TagStore::load_sqlite_readonly(&path).unwrap();
        assert_eq!(loaded.rules, original.rules);
        assert_eq!(loaded.marks, original.marks);
        assert_eq!(loaded.display_labels, original.display_labels);
    }

    #[test]
    fn display_labels_follow_explicit_moves_and_forgetting() {
        let mut store = TagStore::default();
        let old = Path::new("original.mov");
        let moved = PathBuf::from("subfolder/original.mov");
        let relocated = PathBuf::from("organized/original.mov");
        store
            .display_labels
            .insert(old.into(), "显示名称.mov".into());
        store.move_media_record(old, moved.clone(), "original".into());
        assert_eq!(store.display_label(old), None);
        assert_eq!(store.display_label(&moved), Some("显示名称.mov"));
        store.relocate_media_record(&moved, relocated.clone());
        assert_eq!(store.display_label(&moved), None);
        assert_eq!(store.display_label(&relocated), Some("显示名称.mov"));
        assert_eq!(
            store.original_names.get(&relocated).map(String::as_str),
            Some("original")
        );
        store.forget_media(&relocated);
        assert!(store.display_labels.is_empty());
        assert!(store.original_names.is_empty());
    }

    #[test]
    fn legacy_tsv_without_labels_still_loads() {
        let fixture = Fixture::new();
        let path = fixture.0.join("tags.tsv");
        fs::write(
            &path,
            format!("# Folder DIT tags v1\nM\t{}\t\t\n", encode("original.mov")),
        )
        .unwrap();
        let loaded = TagStore::load(&path).unwrap();
        assert!(loaded.display_labels.is_empty());
        assert!(loaded.marks.contains_key(Path::new("original.mov")));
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

fn database_identity(path: &Path) -> Result<PathBuf, String> {
    if path.exists() {
        return path.canonicalize().map_err(|e| e.to_string());
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(path)
    };
    let parent = absolute
        .parent()
        .ok_or("数据库路径缺少父目录")?
        .canonicalize()
        .map_err(|e| e.to_string())?;
    Ok(parent.join(absolute.file_name().ok_or("数据库路径缺少文件名")?))
}

#[path = "tagging_sqlite.rs"]
mod sqlite_schema;

#[cfg(test)]
#[path = "tagging_schema_tests.rs"]
mod schema_tests;
