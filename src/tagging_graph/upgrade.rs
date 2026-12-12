//! A writable LadybugDB open can change the on-disk format at the next
//! checkpoint, even without user edits. Only let it upgrade a private copy.
use super::{Connection, TagStore, open_database, read, rows};
use crate::file_ops::{copy_verified_snapshot, publish_file_without_overwrite};
use crate::media_identity::same_snapshot;
use crate::project_storage::{sync_directory, unique_path};
use std::fs::{self, File};
use std::io::{self, Read, Seek};
use std::path::Path;

#[path = "exchange.rs"]
mod exchange;

type UpgradeError = Box<dyn std::error::Error>;

pub(super) fn prepare(path: &Path) -> Result<(), String> {
    prepare_existing(path).map_err(|error| format!("Cannot prepare project graph: {error}"))
}

// Both handles must allow the source to stay open and locked through the
// identity probes and replacement. Keep Rust's default sharing explicit.
#[cfg(windows)]
const UPGRADE_SHARE_MODE: u32 = {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE
};

pub(super) fn open_source(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(UPGRADE_SHARE_MODE);
    }
    options.open(path)
}

fn prepare_existing(path: &Path) -> Result<(), UpgradeError> {
    let mut source = open_source(path)?;
    let previous = storage_version(&mut source)?;
    let current = lbug::get_storage_version();
    if previous == current {
        return Ok(());
    }
    if previous > current {
        return Err("Project graph requires a newer version of Folder DIT".into());
    }
    upgrade(path, source, previous)
}

// The engine serializes four magic bytes followed by a native uint64_t.
// All supported targets use little-endian storage.
fn storage_version(source: &mut File) -> Result<u64, UpgradeError> {
    let mut magic = [0; 4];
    source.read_exact(&mut magic)?;
    if &magic != b"LBUG" {
        return Err("Invalid project graph header".into());
    }
    let mut version = [0; 8];
    source.read_exact(&mut version)?;
    Ok(u64::from_le_bytes(version))
}

#[cfg(unix)]
pub(super) fn lock_source(source: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // Match the engine's whole-file POSIX record lock. flock(2) is independent
    // of it on Linux. Hold the descriptor through publication.
    let mut lock = libc::flock {
        l_type: libc::F_WRLCK as _,
        l_whence: libc::SEEK_SET as _,
        // SAFETY: Zero is valid for the remaining numeric fields. A zero
        // start and length cover the entire file, including future growth.
        ..unsafe { std::mem::zeroed() }
    };
    // SAFETY: The descriptor and flock outlive this nonblocking call.
    if unsafe { libc::fcntl(source.as_raw_fd(), libc::F_SETLK, &mut lock) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(unix))]
pub(super) fn lock_source(source: &File) -> io::Result<()> {
    source.try_lock().map_err(Into::into)
}

#[cfg(windows)]
fn file_identity(file: &File) -> io::Result<(u64, [u8; 16])> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
    };
    // The older 64-bit file index is not unique on ReFS.
    let mut info = FILE_ID_INFO::default();
    // SAFETY: The borrowed handle lives through this synchronous call and the
    // output buffer has the type and size required by FileIdInfo.
    let success = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&raw mut info).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if success == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((info.VolumeSerialNumber, info.FileId.Identifier))
}

fn source_unchanged(path: &Path, source: &File, original: &fs::Metadata) -> io::Result<bool> {
    if !same_snapshot(original, &source.metadata()?) {
        return Ok(false);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        };
        // Inspect the entry that rename will replace, without following a link.
        let current = File::options()
            .share_mode(UPGRADE_SHARE_MODE)
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        Ok(same_snapshot(original, &current.metadata()?)
            && file_identity(source)? == file_identity(&current)?)
    }
    #[cfg(not(windows))]
    {
        // same_snapshot checks device and inode on Unix. Opening and closing
        // another handle here would drop our POSIX record lock.
        Ok(same_snapshot(original, &fs::symlink_metadata(path)?))
    }
}

fn require_standalone(path: &Path) -> Result<(), UpgradeError> {
    for suffix in ["wal", "wal.checkpoint", "shadow", "pinned.tmp"] {
        if path.with_added_extension(suffix).try_exists()? {
            return Err("Pending graph recovery. Open and close the project in the previous app before upgrading. Keep the database and its sidecars together.".into());
        }
    }
    Ok(())
}

// The caller holds the shared handle registry while opening the live graph.
// Use private database handles for the staged files to avoid re-entering it.
fn snapshot(path: &Path) -> Result<(TagStore, i64), UpgradeError> {
    let db = open_database(path, true)?;
    let connection = Connection::new(&db)?;
    Ok(read(&connection)?)
}

fn upgrade(path: &Path, mut source: File, previous: u64) -> Result<(), UpgradeError> {
    lock_source(&source).map_err(|e| format!("Cannot lock the project for upgrade: {e}"))?;
    let original = source.metadata()?;
    source.rewind()?;
    if storage_version(&mut source)? != previous || !source_unchanged(path, &source, &original)? {
        return Err("Project graph changed before upgrade. Reopen the project.".into());
    }
    require_standalone(path)?;
    let directory = path.parent().ok_or("Missing project graph directory")?;
    let work = tempfile::Builder::new()
        .prefix(".graph-upgrade-")
        .tempdir_in(directory)?;
    let backup = work.path().join("original.lbug");
    source.rewind()?;
    copy_verified_snapshot(&mut source, &backup)?;
    let (before, next_media) = snapshot(&backup)?;

    let staged = work.path().join("project.lbug");
    fs::copy(&backup, &staged)?;
    {
        let db = open_database(&staged, false)?;
        let connection = Connection::new(&db)?;
        rows(&connection, "CHECKPOINT")?;
    }
    require_standalone(&staged)?;
    let mut upgraded = File::options().read(true).write(true).open(&staged)?;
    upgraded.sync_all()?;
    if storage_version(&mut upgraded)? != lbug::get_storage_version() {
        return Err("LadybugDB did not finish upgrading the staged graph".into());
    }
    drop(upgraded);
    let (after, upgraded_next_media) = snapshot(&staged)?;
    before.verify_migration(&after)?;
    if before.graph_revision != after.graph_revision
        || before.next_id != after.next_id
        || next_media != upgraded_next_media
        || before.media_records != after.media_records
        || before.marks != after.marks
    {
        return Err("The upgraded graph differs from the original project".into());
    }

    let backups = directory.join("backups");
    fs::create_dir_all(&backups)
        .map_err(|e| format!("Cannot create the project backup directory: {e}"))?;
    // The verified copy keeps the source mtime. Put the upgrade time in
    // the name so users can distinguish backups after a rollback.
    let time = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
    let prefix = format!("project-before-upgrade-v{previous}-{time}");
    let destination = unique_path(&backups, &prefix, "lbug");
    publish_file_without_overwrite(&backup, &destination)
        .map_err(|e| format!("Cannot save the pre-upgrade backup: {e}"))?;
    sync_directory(&backups)?;
    sync_directory(directory)?;

    replace_if_unchanged(path, &staged, source, &original)
}

pub(super) fn replace_if_unchanged(
    path: &Path,
    staged: &Path,
    source: File,
    original: &fs::Metadata,
) -> Result<(), UpgradeError> {
    require_standalone(path)?;
    if !source_unchanged(path, &source, original)? {
        return Err("Project graph changed during upgrade. Reopen the project.".into());
    }
    exchange_and_verify(path, staged, source, original)
}

// A writer can replace the directory entry after the last identity check.
// Capture the file displaced by the operation itself outside TempDir cleanup.
pub(super) fn exchange_and_verify(
    path: &Path,
    staged: &Path,
    source: File,
    original: &fs::Metadata,
) -> Result<(), UpgradeError> {
    let directory = path.parent().ok_or("Missing project graph directory")?;
    let recovery = path.with_added_extension("upgrade");
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&recovery)?;
    }
    #[cfg(not(unix))]
    fs::create_dir(&recovery)?;
    sync_directory(directory)?;
    let displaced = recovery.join("exchange.lbug");
    if let Err(error) = exchange::replace(path, staged, &displaced) {
        // An OS failure can leave one of the databases in recovery.
        // Remove only an empty directory, never its contents.
        let _ = fs::remove_dir(&recovery);
        return Err(format!(
            "Cannot exchange project databases: {error}. Keep any .upgrade directory for recovery."
        )
        .into());
    }
    sync_directory(&recovery)?;
    sync_directory(directory)?;
    if !source_unchanged(&displaced, &source, original)? {
        return Err("Project graph changed during replacement. Preserve project.lbug and project.lbug.upgrade/exchange.lbug for recovery.".into());
    }
    require_standalone(path).map_err(|_| {
        "Cannot confirm a clean exchange. Preserve the database, companion files and .upgrade directory for recovery."
    })?;
    // Only this verified old file may enter the disposable staging directory.
    fs::rename(displaced, staged)?;
    drop(source);
    fs::remove_dir(&recovery)?;
    sync_directory(directory)?;
    Ok(())
}
