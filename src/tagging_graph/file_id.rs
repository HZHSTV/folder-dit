//! Stable identities for the handle registry and the locked upgrade source.
use std::io;
use std::path::Path;

#[cfg(unix)]
pub(super) type FileId = (u64, u64);

#[cfg(unix)]
pub(super) fn at(path: &Path) -> io::Result<FileId> {
    use std::os::unix::fs::MetadataExt;
    // Opening and closing another descriptor would drop the engine's POSIX lock.
    let metadata = std::fs::metadata(path)?;
    Ok((metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
use std::fs::File;

#[cfg(windows)]
pub(super) type FileId = (u64, [u8; 16]);

// Both handles must allow the source to stay open and locked through the
// identity probes and replacement. Keep Rust's default sharing explicit.
#[cfg(windows)]
pub(super) const SHARE_MODE: u32 = {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE
};

#[cfg(windows)]
pub(super) fn open_entry(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    };
    // Inspect the entry that rename will replace, without following a link.
    File::options()
        .share_mode(SHARE_MODE)
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

#[cfg(windows)]
pub(super) fn at(path: &Path) -> io::Result<FileId> {
    from_handle(&open_entry(path)?)
}

#[cfg(windows)]
pub(super) fn from_handle(file: &File) -> io::Result<FileId> {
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

// Preserve the canonical path fallback on targets without native file IDs.
#[cfg(not(any(unix, windows)))]
pub(super) type FileId = std::path::PathBuf;

#[cfg(not(any(unix, windows)))]
pub(super) fn at(path: &Path) -> io::Result<FileId> {
    path.canonicalize()
}
