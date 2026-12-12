//! Project-local metadata creation and checked migration from older storage.

use crate::tagging::TagStore;
use std::ffi::{CStr, CString};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static NEXT_TEMPORARY: AtomicU64 = AtomicU64::new(0);

pub fn project_database_path(project_root: &Path) -> PathBuf {
    project_root.join(".dit-folder").join("project.lbug")
}

/// A failed replacement can leave either name holding the newer graph.
/// Never create an empty project or repeat legacy migration over that state.
pub(crate) fn check_upgrade_recovery(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path.with_added_extension("upgrade")) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
        Ok(_) => Err("Graph upgrade in progress or interrupted. Close other instances. If this persists, preserve the database, its .upgrade directory and backups for recovery.".into()),
    }
}

/// Open the authoritative local database or create it from a checked snapshot.
/// Legacy databases remain untouched recovery sources; future opens use only
/// the published local database. Never copy a live SQLite database as a file.
pub fn open_project_database(
    project_root: &Path,
    legacy_db: Option<&Path>,
    legacy_tsv: Option<&Path>,
) -> Result<(PathBuf, TagStore), String> {
    let destination = project_database_path(project_root);
    check_upgrade_recovery(&destination)?;
    if destination
        .try_exists()
        .map_err(|error| error.to_string())?
    {
        return open_authoritative(destination);
    }
    let directory = destination.parent().ok_or("无法确定项目元数据目录")?;
    fs::create_dir_all(directory).map_err(|error| format!("无法创建项目元数据目录：{error}"))?;
    let staging = tempfile::Builder::new()
        .prefix(".project-migration-")
        .tempdir_in(directory)
        .map_err(|e| e.to_string())?;
    let staged_graph = staging.path().join("project.lbug");
    let local_sqlite = directory.join("project.sqlite3");
    let source_db = if local_sqlite.try_exists().map_err(|e| e.to_string())? {
        existing_file(Some(&local_sqlite))?
    } else {
        existing_file(legacy_db)?
    };
    let store = if let Some(source) = source_db {
        let backups = directory.join("backups");
        fs::create_dir_all(&backups).map_err(|error| error.to_string())?;
        let mut backup = TemporaryDatabase::reserve(&backups, "project-before-graph")?;
        sqlite_snapshot(&source, &backup.path)?;
        make_standalone(&backup.path)?;
        let store = TagStore::load_sqlite_readonly(&backup.path)?;
        OpenOptions::new()
            .read(true)
            .write(true)
            .open(&backup.path)
            .and_then(|file| file.sync_all())
            .map_err(|e| e.to_string())?;
        sync_directory(&backups)?;
        backup.keep();
        store
    } else if let Some(source) = resolve_legacy_tsv(legacy_tsv)? {
        let original = fs::read(&source).map_err(|error| error.to_string())?;
        let store = TagStore::load(&source)?;
        if fs::read(&source).map_err(|error| error.to_string())? != original {
            return Err("旧标签文件在迁移期间发生变化，请重试".into());
        }
        let backups = directory.join("backups");
        fs::create_dir_all(&backups).map_err(|error| error.to_string())?;
        let backup = unique_path(&backups, "tags-before-graph", "tsv");
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&backup)
            .map_err(|e| e.to_string())?;
        file.write_all(&original)
            .and_then(|()| file.sync_all())
            .map_err(|e| e.to_string())?;
        if fs::read(&backup).map_err(|e| e.to_string())? != original {
            return Err("旧标签备份校验失败".into());
        }
        sync_directory(&backups)?;
        store
    } else {
        TagStore::default()
    };
    // Dropping every writer checkpoints the graph before checking and publishing.
    store.save_project(&staged_graph)?;
    {
        let verified = TagStore::load_project_readonly(&staged_graph)?;
        store.verify_migration(&verified)?;
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(&staged_graph)
        .and_then(|file| file.sync_all())
        .map_err(|e| e.to_string())?;
    check_upgrade_recovery(&destination)?;
    match crate::file_ops::publish_file_without_overwrite(&staged_graph, &destination) {
        Ok(()) => {
            sync_directory(directory)?;
            sync_directory(project_root)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            // A concurrent opener won. Its local database remains authoritative.
        }
        Err(error) => return Err(format!("无法发布项目数据库：{error}")),
    }
    // Reload at the final path: the backend associates stable media IDs with the
    // database origin and must not retain the temporary path as that origin.
    open_authoritative(destination)
}

fn open_authoritative(path: PathBuf) -> Result<(PathBuf, TagStore), String> {
    let metadata =
        fs::metadata(&path).map_err(|error| format!("无法读取本地项目数据库：{error}"))?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err("本地项目数据库不是有效文件；已保留原文件，未用旧数据库替换".into());
    }
    let store = TagStore::load_project(&path)?;
    Ok((path, store))
}

fn existing_file(path: Option<&Path>) -> Result<Option<PathBuf>, String> {
    let Some(path) = path else { return Ok(None) };
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(Some(path.to_path_buf())),
        Ok(_) => Err(format!("旧项目数据库不是文件：{}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("无法读取旧项目数据库：{error}")),
    }
}

fn resolve_legacy_tsv(path: Option<&Path>) -> Result<Option<PathBuf>, String> {
    let Some(path) = path else { return Ok(None) };
    for candidate in [
        path.to_path_buf(),
        path.with_extension("tags.bak"),
        path.with_extension("tags.tmp"),
    ] {
        match fs::metadata(&candidate) {
            Ok(metadata) if metadata.is_file() => return Ok(Some(candidate)),
            Ok(_) => return Err(format!("旧标签配置不是文件：{}", candidate.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("无法读取旧标签配置：{error}")),
        }
    }
    Ok(None)
}

pub(crate) fn unique_path(directory: &Path, prefix: &str, extension: &str) -> PathBuf {
    loop {
        let path = directory.join(format!(
            "{prefix}-{}-{}.{extension}",
            std::process::id(),
            NEXT_TEMPORARY.fetch_add(1, Ordering::Relaxed)
        ));
        if !path.exists() {
            return path;
        }
    }
}

struct TemporaryDatabase {
    path: PathBuf,
    remove_on_drop: bool,
}

impl TemporaryDatabase {
    fn reserve(directory: &Path, prefix: &str) -> Result<Self, String> {
        let path = unique_path(directory, prefix, "sqlite3");
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| format!("无法创建临时数据库：{error}"))?;
        Ok(Self {
            path,
            remove_on_drop: true,
        })
    }

    fn keep(&mut self) {
        self.remove_on_drop = false;
    }
}

impl Drop for TemporaryDatabase {
    fn drop(&mut self) {
        if self.remove_on_drop {
            for suffix in ["", "-wal", "-shm", "-journal"] {
                let mut name = self.path.as_os_str().to_owned();
                name.push(suffix);
                let _ = fs::remove_file(PathBuf::from(name));
            }
        }
    }
}

struct Database(*mut libsqlite3_sys::sqlite3);

impl Database {
    fn open(path: &Path, writable: bool) -> Result<Self, String> {
        let filename = CString::new(path.to_str().ok_or("数据库路径不是有效 UTF-8")?)
            .map_err(|_| "数据库路径包含 NUL 字符")?;
        let mut pointer = std::ptr::null_mut();
        let flags = if writable {
            libsqlite3_sys::SQLITE_OPEN_READWRITE
        } else {
            libsqlite3_sys::SQLITE_OPEN_READONLY
        } | libsqlite3_sys::SQLITE_OPEN_FULLMUTEX;
        let status = unsafe {
            libsqlite3_sys::sqlite3_open_v2(
                filename.as_ptr(),
                &mut pointer,
                flags,
                std::ptr::null(),
            )
        };
        if status != libsqlite3_sys::SQLITE_OK {
            let message = sqlite_message(pointer);
            if !pointer.is_null() {
                unsafe {
                    libsqlite3_sys::sqlite3_close(pointer);
                }
            }
            return Err(format!("无法打开迁移数据库：{message}"));
        }
        unsafe {
            libsqlite3_sys::sqlite3_busy_timeout(pointer, 1000);
        }
        let status = unsafe {
            libsqlite3_sys::sqlite3_exec(
                pointer,
                c"PRAGMA foreign_keys=ON".as_ptr(),
                None,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if status != libsqlite3_sys::SQLITE_OK {
            let message = sqlite_message(pointer);
            unsafe {
                libsqlite3_sys::sqlite3_close(pointer);
            }
            return Err(format!("无法启用迁移连接的外键检查：{message}"));
        }
        Ok(Self(pointer))
    }

    fn scalar(&self, sql: &str) -> Result<String, String> {
        let sql = CString::new(sql).map_err(|error| error.to_string())?;
        let mut statement = std::ptr::null_mut();
        let status = unsafe {
            libsqlite3_sys::sqlite3_prepare_v2(
                self.0,
                sql.as_ptr(),
                -1,
                &mut statement,
                std::ptr::null_mut(),
            )
        };
        if status != libsqlite3_sys::SQLITE_OK {
            return Err(sqlite_message(self.0));
        }
        let result =
            if unsafe { libsqlite3_sys::sqlite3_step(statement) } == libsqlite3_sys::SQLITE_ROW {
                let value = unsafe { libsqlite3_sys::sqlite3_column_text(statement, 0) };
                if value.is_null() {
                    Err("SQLite 校验没有返回结果".into())
                } else {
                    Ok(unsafe { CStr::from_ptr(value.cast()) }
                        .to_string_lossy()
                        .into_owned())
                }
            } else {
                Err(sqlite_message(self.0))
            };
        unsafe {
            libsqlite3_sys::sqlite3_finalize(statement);
        }
        result
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        unsafe {
            libsqlite3_sys::sqlite3_close(self.0);
        }
    }
}

fn sqlite_message(database: *mut libsqlite3_sys::sqlite3) -> String {
    if database.is_null() {
        return "SQLite 无法分配数据库连接".into();
    }
    unsafe { CStr::from_ptr(libsqlite3_sys::sqlite3_errmsg(database)) }
        .to_string_lossy()
        .into_owned()
}

fn sqlite_snapshot(source: &Path, destination: &Path) -> Result<(), String> {
    let source = Database::open(source, false)?;
    let destination = Database::open(destination, true)?;
    let backup = unsafe {
        libsqlite3_sys::sqlite3_backup_init(
            destination.0,
            c"main".as_ptr(),
            source.0,
            c"main".as_ptr(),
        )
    };
    if backup.is_null() {
        return Err(format!(
            "无法开始 SQLite 备份：{}",
            sqlite_message(destination.0)
        ));
    }
    let started = Instant::now();
    let result = loop {
        match unsafe { libsqlite3_sys::sqlite3_backup_step(backup, 128) } {
            libsqlite3_sys::SQLITE_DONE => break Ok(()),
            libsqlite3_sys::SQLITE_OK => {}
            libsqlite3_sys::SQLITE_BUSY | libsqlite3_sys::SQLITE_LOCKED => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                break Err(format!(
                    "SQLite 备份失败：{}",
                    sqlite_message(destination.0)
                ));
            }
        }
        if started.elapsed() > Duration::from_secs(30) {
            break Err("SQLite 备份等待超时；原数据库已保留".into());
        }
    };
    let finished = unsafe { libsqlite3_sys::sqlite3_backup_finish(backup) };
    result?;
    if finished != libsqlite3_sys::SQLITE_OK {
        return Err(format!(
            "SQLite 备份提交失败：{}",
            sqlite_message(destination.0)
        ));
    }
    Ok(())
}

fn make_standalone(path: &Path) -> Result<(), String> {
    let database = Database::open(path, true)?;
    if database.scalar("PRAGMA journal_mode=DELETE")? != "delete" {
        return Err("无法将迁移数据库转换为独立文件".into());
    }
    if database.scalar("PRAGMA integrity_check")? != "ok" {
        return Err("迁移数据库完整性检查失败".into());
    }
    Ok(())
}

pub(crate) fn sync_directory(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| format!("无法同步项目元数据目录：{error}"))?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "folder-storage-{}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT_TEMPORARY.fetch_add(1, Ordering::Relaxed),
            ));
            fs::create_dir_all(path.join("media")).unwrap();
            Self(path)
        }

        fn project(&self) -> PathBuf {
            self.0.join("media")
        }
        fn legacy(&self) -> PathBuf {
            self.0.join("old/project.sqlite3")
        }

        fn assert_no_temporary_files(&self) {
            for entry in fs::read_dir(self.project().join(".dit-folder")).unwrap() {
                let name = entry.unwrap().file_name();
                assert!(!name.to_string_lossy().starts_with(".project-migration"));
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn labelled_store() -> TagStore {
        let mut store = TagStore::default();
        store
            .display_labels
            .insert("旅行/clip.mov".into(), "原始素材显示名称.mov".into());
        store
    }

    #[test]
    fn migration_preserves_labels_and_keeps_a_checked_legacy_backup() {
        let fixture = Fixture::new();
        let original = labelled_store();
        original.save_sqlite(&fixture.legacy()).unwrap();
        let before = fs::read(fixture.legacy()).unwrap();
        let (path, loaded) =
            open_project_database(&fixture.project(), Some(&fixture.legacy()), None).unwrap();
        assert_eq!(path, project_database_path(&fixture.project()));
        assert_eq!(loaded.display_labels, original.display_labels);
        assert_eq!(fs::read(fixture.legacy()).unwrap(), before);
        let backups = fs::read_dir(fixture.project().join(".dit-folder/backups"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        assert_eq!(backups.len(), 1);
        assert_eq!(
            TagStore::load_sqlite_readonly(&backups[0])
                .unwrap()
                .display_labels,
            original.display_labels
        );
        fixture.assert_no_temporary_files();
    }

    #[test]
    fn local_database_is_authoritative_even_if_legacy_is_invalid() {
        let fixture = Fixture::new();
        let original = labelled_store();
        original
            .save_project(&project_database_path(&fixture.project()))
            .unwrap();
        fs::create_dir_all(fixture.legacy().parent().unwrap()).unwrap();
        fs::write(fixture.legacy(), b"not a database").unwrap();
        let (_, loaded) =
            open_project_database(&fixture.project(), Some(&fixture.legacy()), None).unwrap();
        assert_eq!(loaded.display_labels, original.display_labels);
        assert!(!fixture.project().join(".dit-folder/backups").exists());
    }

    #[test]
    fn invalid_legacy_database_is_not_published_and_temporary_files_are_removed() {
        let fixture = Fixture::new();
        fs::create_dir_all(fixture.legacy().parent().unwrap()).unwrap();
        fs::write(fixture.legacy(), b"not a database").unwrap();
        assert!(open_project_database(&fixture.project(), Some(&fixture.legacy()), None).is_err());
        assert!(!project_database_path(&fixture.project()).exists());
        assert_eq!(fs::read(fixture.legacy()).unwrap(), b"not a database");
        fixture.assert_no_temporary_files();
    }

    #[test]
    fn invalid_local_database_is_never_replaced_by_legacy() {
        let fixture = Fixture::new();
        labelled_store().save_sqlite(&fixture.legacy()).unwrap();
        let local = project_database_path(&fixture.project());
        fs::create_dir_all(local.parent().unwrap()).unwrap();
        fs::write(&local, b"broken local database").unwrap();
        assert!(open_project_database(&fixture.project(), Some(&fixture.legacy()), None).is_err());
        assert_eq!(fs::read(local).unwrap(), b"broken local database");
    }

    #[test]
    fn legacy_tsv_is_backed_up_and_migrated_without_changing_source() {
        let fixture = Fixture::new();
        let legacy = fixture.0.join("tags.tsv");
        let original = labelled_store();
        original.save(&legacy).unwrap();
        let bytes = fs::read(&legacy).unwrap();
        let (_, loaded) = open_project_database(&fixture.project(), None, Some(&legacy)).unwrap();
        assert_eq!(loaded.display_labels, original.display_labels);
        assert_eq!(fs::read(&legacy).unwrap(), bytes);
        let backup = fs::read_dir(fixture.project().join(".dit-folder/backups"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(fs::read(backup).unwrap(), bytes);
        fixture.assert_no_temporary_files();
    }

    #[test]
    fn invalid_legacy_tsv_location_does_not_create_an_empty_local_database() {
        let fixture = Fixture::new();
        let legacy = fixture.0.join("tags.tsv");
        fs::create_dir(&legacy).unwrap();
        assert!(open_project_database(&fixture.project(), None, Some(&legacy)).is_err());
        assert!(!project_database_path(&fixture.project()).exists());
        assert!(legacy.is_dir());
        fixture.assert_no_temporary_files();
    }

    #[test]
    fn fresh_project_gets_a_local_database_without_legacy_locations() {
        let fixture = Fixture::new();
        let (path, store) = open_project_database(&fixture.project(), None, None).unwrap();
        assert_eq!(path, project_database_path(&fixture.project()));
        assert!(store.display_labels.is_empty());
        assert!(!fixture.0.join("old").exists());
        fixture.assert_no_temporary_files();
    }

    #[test]
    fn sqlite_backup_reads_committed_wal_pages_while_source_connection_stays_open() {
        let fixture = Fixture::new();
        labelled_store().save_sqlite(&fixture.legacy()).unwrap();
        let live = Database::open(&fixture.legacy(), true).unwrap();
        live.scalar("PRAGMA journal_mode=WAL").unwrap();
        let sql = c"PRAGMA wal_autocheckpoint=0; CREATE TABLE migration_wal_fixture(value TEXT); INSERT INTO migration_wal_fixture VALUES ('committed WAL data');";
        assert_eq!(
            unsafe {
                libsqlite3_sys::sqlite3_exec(
                    live.0,
                    sql.as_ptr(),
                    None,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            },
            libsqlite3_sys::SQLITE_OK
        );
        let (local, _) =
            open_project_database(&fixture.project(), Some(&fixture.legacy()), None).unwrap();
        let _graph = TagStore::load_project(&local).unwrap();
        let backup = fs::read_dir(fixture.project().join(".dit-folder/backups"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let copy = Database::open(&backup, false).unwrap();
        assert_eq!(
            copy.scalar("SELECT value FROM migration_wal_fixture")
                .unwrap(),
            "committed WAL data"
        );
        fixture.assert_no_temporary_files();
    }
}
