//! Preserve the file that actually occupied the live name at replacement.
//! Never fall back to overwriting it if the filesystem cannot exchange files.
use std::io;
use std::path::Path;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn replace(path: &Path, staged: &Path, displaced: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    use crate::file_ops::exchange_files;

    // The private recovery directory is newly reserved by this upgrader.
    std::fs::rename(staged, displaced)?;
    exchange_files(path, displaced)
}

#[cfg(target_os = "linux")]
fn exchange_files(path: &Path, displaced: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let live = CString::new(path.as_os_str().as_bytes())?;
    let other = CString::new(displaced.as_os_str().as_bytes())?;
    // SAFETY: Both C strings are valid for the synchronous exchange call.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            live.as_ptr(),
            libc::AT_FDCWD,
            other.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn replace(path: &Path, staged: &Path, displaced: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;

    fn wide(path: &Path) -> io::Result<Vec<u16>> {
        // Keep long-path support without resolving the final directory entry.
        let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        let absolute = parent.canonicalize()?.join(name);
        Ok(absolute.as_os_str().encode_wide().chain([0]).collect())
    }
    let live = wide(path)?;
    let replacement = wide(staged)?;
    let backup = wide(displaced)?;
    // SAFETY: All three NUL-terminated buffers outlive the call. The two
    // reserved arguments must be null. Preserve the OS error on any failure.
    let result = unsafe {
        ReplaceFileW(
            live.as_ptr(),
            replacement.as_ptr(),
            backup.as_ptr(),
            0,
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    if result == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub(super) fn replace(_: &Path, _: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
