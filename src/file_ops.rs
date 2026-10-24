use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(windows)]
mod fastcopy;
mod verification;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CopyOptions {
    /// Hash all copied content and read it back before a move may remove its
    /// source. Disabling this does not disable size or no-overwrite checks.
    pub verify_hash: bool,
}

impl Default for CopyOptions {
    fn default() -> Self {
        Self { verify_hash: true }
    }
}

/// Converts an offset-bearing FFprobe creation time to the system local date.
pub fn media_date_from_capture_time(value: &str) -> Option<String> {
    Some(
        capture_time_in_timezone(value, &chrono::Local)?
            .format("%Y%m%d")
            .to_string(),
    )
}

/// Displays a shooting instant in the system timezone, using its offset at that instant.
/// Timestamps without an explicit source timezone are deliberately left unconverted.
pub fn display_capture_time(value: &str) -> Option<String> {
    display_capture_time_in_timezone(value, &chrono::Local)
}

fn capture_time_in_timezone<Tz: chrono::TimeZone>(
    value: &str,
    timezone: &Tz,
) -> Option<chrono::DateTime<Tz>> {
    Some(
        chrono::DateTime::parse_from_rfc3339(value)
            .ok()?
            .with_timezone(timezone),
    )
}

fn display_capture_time_in_timezone<Tz: chrono::TimeZone>(
    value: &str,
    timezone: &Tz,
) -> Option<String>
where
    Tz::Offset: std::fmt::Display,
{
    Some(
        capture_time_in_timezone(value, timezone)?
            .format("%Y-%m-%d %H:%M:%S %:z")
            .to_string(),
    )
}

pub fn media_date_from_modified(time: SystemTime) -> Option<String> {
    Some(
        system_time_utc(time)?
            .with_timezone(&chrono::Local)
            .format("%Y%m%d")
            .to_string(),
    )
}

fn system_time_utc(time: SystemTime) -> Option<chrono::DateTime<chrono::Utc>> {
    let (seconds, nanoseconds) = match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => (
            i64::try_from(duration.as_secs()).ok()?,
            duration.subsec_nanos(),
        ),
        Err(error) => {
            let duration = error.duration();
            let seconds = i64::try_from(duration.as_secs()).ok()?.checked_neg()?;
            if duration.subsec_nanos() == 0 {
                (seconds, 0)
            } else {
                // Chrono timestamps floor negative fractional seconds instead of truncating.
                (
                    seconds.checked_sub(1)?,
                    1_000_000_000 - duration.subsec_nanos(),
                )
            }
        }
    };
    chrono::DateTime::from_timestamp(seconds, nanoseconds)
}

pub fn is_valid_manual_date(value: &str) -> bool {
    if value.len() != 8 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let year = value[..4].parse::<i64>().ok();
    let month = value[4..6].parse::<i64>().ok();
    let day = value[6..8].parse::<i64>().ok();
    matches!((year, month, day), (Some(year), Some(month), Some(day)) if valid_date(year, month, day))
}

pub fn move_file_without_overwrite(source: &Path, destination: &Path) -> std::io::Result<()> {
    move_file_without_overwrite_with_options(source, destination, CopyOptions::default())
}

pub fn move_file_without_overwrite_with_options(
    source: &Path,
    destination: &Path,
    options: CopyOptions,
) -> std::io::Result<()> {
    if let Err(link_error) = fs::hard_link(source, destination) {
        if link_error.kind() == std::io::ErrorKind::AlreadyExists {
            return Err(link_error);
        }
        copy_file_without_overwrite_with_options(source, destination, options)?;
    }
    if let Err(error) = fs::remove_file(source) {
        let _ = fs::remove_file(destination);
        return Err(error);
    }
    Ok(())
}

/// Copy file data without replacing a destination or removing the source.
/// Windows uses an installed FastCopy when available; other systems and
/// machines without FastCopy retain the built-in copy implementation.
/// Full-content hash verification is enabled by default.
pub fn copy_file_without_overwrite(source: &Path, destination: &Path) -> std::io::Result<()> {
    copy_file_without_overwrite_with_options(source, destination, CopyOptions::default())
}

pub fn copy_file_without_overwrite_with_options(
    source: &Path,
    destination: &Path,
    options: CopyOptions,
) -> std::io::Result<()> {
    #[cfg(windows)]
    if let Some(executable) = fastcopy::detect() {
        return fastcopy::copy(source, destination, &executable, options);
    }
    copy_file_native(source, destination, options)
}

fn copy_file_native(
    source: &Path,
    destination: &Path,
    options: CopyOptions,
) -> std::io::Result<()> {
    copy_file_native_with_verifier(source, destination, options, verification::verify)
}

fn copy_file_native_with_verifier(
    source: &Path,
    destination: &Path,
    options: CopyOptions,
    verify: impl FnOnce(&Path, &[u8; 32], u64) -> std::io::Result<()>,
) -> std::io::Result<()> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};

    let mut destination_created = false;
    let result = (|| {
        let mut source_options = fs::OpenOptions::new();
        source_options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            source_options.share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ);
        }
        let mut input = source_options.open(source)?;
        let source_metadata = input.metadata()?;
        if !source_metadata.is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "只能复制文件",
            ));
        }
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination)?;
        destination_created = true;
        let mut hash = options.verify_hash.then(Sha256::new);
        let mut buffer = [0_u8; 1024 * 1024];
        loop {
            let count = input.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            output.write_all(&buffer[..count])?;
            if let Some(hash) = hash.as_mut() {
                hash.update(&buffer[..count]);
            }
        }
        let mut times = fs::FileTimes::new();
        if let Ok(modified) = source_metadata.modified() {
            times = times.set_modified(modified);
        }
        if let Ok(accessed) = source_metadata.accessed() {
            times = times.set_accessed(accessed);
        }
        output.set_times(times)?;
        output.sync_all()?;
        if output.metadata()?.len() != source_metadata.len() {
            return Err(std::io::Error::other("复制后的文件大小与原文件不一致"));
        }
        drop(output);
        if let Some(hash) = hash {
            verify(destination, &hash.finalize().into(), source_metadata.len())?;
        }
        fs::set_permissions(destination, source_metadata.permissions())?;
        Ok(())
    })();
    if result.is_err() && destination_created {
        let _ = fs::remove_file(destination);
    }
    result
}

/// Publish a completed temporary file on the same filesystem without replacing
/// any destination. macOS's exclusive rename also works on volumes without
/// hard-link support. Other platforms use an atomic hard-link publication.
pub fn publish_file_without_overwrite(source: &Path, destination: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        unsafe extern "C" {
            fn renamex_np(
                from: *const std::ffi::c_char,
                to: *const std::ffi::c_char,
                flags: u32,
            ) -> i32;
        }
        let from = CString::new(source.as_os_str().as_bytes())?;
        let to = CString::new(destination.as_os_str().as_bytes())?;
        // RENAME_EXCL from the macOS SDK's sys/stdio.h.
        if unsafe { renamex_np(from.as_ptr(), to.as_ptr(), 0x00000004) } == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        fs::hard_link(source, destination)?;
        // Publication has succeeded even if cleanup of the temporary name fails.
        let _ = fs::remove_file(source);
        Ok(())
    }
}

#[cfg(target_os = "macos")]
pub fn move_to_trash(path: &Path) -> Result<(), String> {
    let script = "on run argv\n    tell application \"Finder\" to delete POSIX file (item 1 of argv)\nend run";
    let output = std::process::Command::new("osascript")
        .args(["-e", script])
        .arg(path)
        .output()
        .map_err(|error| format!("无法启动系统回收站：{error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "无法移入系统回收站：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[cfg(target_os = "linux")]
pub fn move_to_trash(path: &Path) -> Result<(), String> {
    let output = std::process::Command::new("gio")
        .args(["trash", "--"])
        .arg(path)
        .output()
        .map_err(|error| format!("无法启动系统回收站（gio）：{error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "无法移入系统回收站：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[cfg(target_os = "windows")]
pub fn move_to_trash(path: &Path) -> Result<(), String> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    #[repr(C)]
    struct FileOperationW {
        window: *mut c_void,
        operation: u32,
        from: *const u16,
        to: *const u16,
        flags: u16,
        aborted: i32,
        mappings: *mut c_void,
        title: *const u16,
    }

    #[link(name = "Shell32")]
    unsafe extern "system" {
        fn SHFileOperationW(operation: *mut FileOperationW) -> i32;
    }

    let mut from: Vec<u16> = path.as_os_str().encode_wide().collect();
    from.extend([0, 0]);
    let mut operation = FileOperationW {
        window: std::ptr::null_mut(),
        operation: 3,
        from: from.as_ptr(),
        to: std::ptr::null(),
        flags: 0x40 | 0x10 | 0x400,
        aborted: 0,
        mappings: std::ptr::null_mut(),
        title: std::ptr::null(),
    };
    let status = unsafe { SHFileOperationW(&mut operation) };
    if status == 0 && operation.aborted == 0 {
        Ok(())
    } else {
        Err(format!("无法移入系统回收站（Windows 错误码 {status}）"))
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub fn move_to_trash(_path: &Path) -> Result<(), String> {
    Err("此操作系统不支持系统回收站".into())
}

fn valid_date(year: i64, month: i64, day: i64) -> bool {
    if year < 1 || !(1..=12).contains(&month) || day < 1 {
        return false;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    day <= days
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, FixedOffset, Local, Utc};
    use std::time::Duration;

    pub(super) struct CopyFixture(pub(super) std::path::PathBuf);

    impl CopyFixture {
        pub(super) fn new() -> Self {
            let mut random = [0; 16];
            getrandom::fill(&mut random).unwrap();
            let directory = std::env::temp_dir()
                .join(format!("folder-copy-{:032x}", u128::from_le_bytes(random)));
            fs::create_dir(&directory).unwrap();
            Self(directory)
        }
    }

    impl Drop for CopyFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn native_copy_preserves_data_and_time_without_removing_source() {
        let fixture = CopyFixture::new();
        let source = fixture.0.join("素材 original.mp4");
        let destination = fixture.0.join("renamed.mp4");
        let data = vec![91; 1024 * 1024 + 123];
        fs::write(&source, &data).unwrap();
        let modified = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        fs::File::options()
            .write(true)
            .open(&source)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(modified))
            .unwrap();
        copy_file_native(&source, &destination, CopyOptions::default()).unwrap();
        assert_eq!(fs::read(&source).unwrap(), data);
        assert_eq!(fs::read(&destination).unwrap(), data);
        assert_eq!(
            fs::metadata(&destination).unwrap().modified().unwrap(),
            modified
        );
        assert_eq!(
            copy_file_native(&source, &destination, CopyOptions::default())
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&destination).unwrap(), data);
    }

    #[test]
    fn moves_refuse_collisions_and_remove_source_only_on_success() {
        let fixture = CopyFixture::new();
        let source = fixture.0.join("original.mp4");
        let destination = fixture.0.join("destination.mp4");
        fs::write(&source, b"source").unwrap();
        fs::write(&destination, b"existing").unwrap();
        assert!(move_file_without_overwrite(&source, &destination).is_err());
        assert_eq!(fs::read(&source).unwrap(), b"source");
        assert_eq!(fs::read(&destination).unwrap(), b"existing");
        fs::remove_file(&destination).unwrap();
        move_file_without_overwrite(&source, &destination).unwrap();
        assert!(!source.exists());
        assert_eq!(fs::read(&destination).unwrap(), b"source");
    }

    #[test]
    fn verified_native_copy_covers_empty_and_partial_sectors() {
        let fixture = CopyFixture::new();
        for length in [0, 1, 4095, 4096, 4097, 1024 * 1024 + 123] {
            let source = fixture.0.join(format!("source-{length}"));
            let destination = fixture.0.join(format!("destination-{length}"));
            let data = vec![37; length];
            fs::write(&source, &data).unwrap();
            copy_file_native(&source, &destination, CopyOptions::default()).unwrap();
            assert_eq!(fs::read(destination).unwrap(), data);
            assert_eq!(fs::read(source).unwrap(), data);
        }
    }

    #[test]
    fn native_hash_detects_same_size_corruption_and_cleans_only_its_output() {
        use std::io::{Seek, SeekFrom, Write};
        let fixture = CopyFixture::new();
        let source = fixture.0.join("source");
        let destination = fixture.0.join("destination");
        let data = vec![37; 1024 * 1024 + 123];
        fs::write(&source, &data).unwrap();
        let result = copy_file_native_with_verifier(
            &source,
            &destination,
            CopyOptions::default(),
            |path, hash, length| {
                let mut file = fs::OpenOptions::new().write(true).open(path)?;
                file.seek(SeekFrom::Start(length - 1))?;
                file.write_all(&[99])?;
                file.sync_all()?;
                drop(file);
                verification::verify(path, hash, length)
            },
        );
        assert!(result.unwrap_err().to_string().contains("哈希校验失败"));
        assert_eq!(fs::read(&source).unwrap(), data);
        assert!(!destination.exists());
    }

    #[test]
    fn disabling_native_hash_skips_readback_but_still_refuses_overwrites() {
        let fixture = CopyFixture::new();
        let source = fixture.0.join("source");
        let destination = fixture.0.join("destination");
        fs::write(&source, b"preserved original").unwrap();
        let options = CopyOptions { verify_hash: false };
        copy_file_native_with_verifier(&source, &destination, options, |_, _, _| {
            panic!("hash disabled")
        })
        .unwrap();
        assert_eq!(fs::read(&destination).unwrap(), b"preserved original");
        fs::write(&source, b"different content").unwrap();
        assert_eq!(
            copy_file_native(&source, &destination, options)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&destination).unwrap(), b"preserved original");
    }

    #[test]
    fn capture_time_converts_source_offsets_across_midnight() {
        let west = FixedOffset::west_opt(5 * 3600).unwrap();
        let east = FixedOffset::east_opt(5 * 3600 + 45 * 60).unwrap();
        assert_eq!(
            display_capture_time_in_timezone("2026-01-01T00:15:00+05:30", &west).as_deref(),
            Some("2025-12-31 13:45:00 -05:00")
        );
        assert_eq!(
            display_capture_time_in_timezone("2025-12-31T23:45:12-04:00", &east).as_deref(),
            Some("2026-01-01 09:30:12 +05:45")
        );
        assert_eq!(
            display_capture_time_in_timezone("2026-07-14T01:02:03.456789Z", &Utc).as_deref(),
            Some("2026-07-14 01:02:03 +00:00")
        );
    }

    #[test]
    fn naive_and_invalid_capture_times_are_not_assigned_a_timezone() {
        for value in [
            "2026-10-14T12:30:00",
            "2026-10-14 12:30:00",
            "2026-10-14",
            "2026-02-30T12:30:00Z",
            "2026-10-14T25:30:00Z",
            "2026-10-14T12:30:00+24:00",
            "not a date",
        ] {
            assert_eq!(display_capture_time(value), None, "accepted {value:?}");
            assert_eq!(
                media_date_from_capture_time(value),
                None,
                "accepted {value:?}"
            );
        }
    }

    #[test]
    fn local_display_and_date_helpers_use_each_instants_system_offset() {
        // Exercise both seasons without changing the process timezone or assuming
        // that the machine is configured for a particular country or DST rule.
        for value in ["2026-01-15T01:30:00Z", "2026-07-15T01:30:00Z"] {
            let parsed = DateTime::parse_from_rfc3339(value).unwrap();
            let local = parsed.with_timezone(&Local);
            assert_eq!(
                display_capture_time(value).unwrap(),
                local.format("%Y-%m-%d %H:%M:%S %:z").to_string()
            );
            let date = local.format("%Y%m%d").to_string();
            assert_eq!(
                media_date_from_capture_time(value).as_deref(),
                Some(date.as_str())
            );
            let modified = UNIX_EPOCH + Duration::from_secs(parsed.timestamp() as u64);
            assert_eq!(
                media_date_from_modified(modified).as_deref(),
                Some(date.as_str())
            );
        }
    }

    #[test]
    fn modified_time_preserves_negative_fractional_seconds() {
        let before_epoch = system_time_utc(UNIX_EPOCH - Duration::from_nanos(100)).unwrap();
        assert_eq!(before_epoch.timestamp(), -1);
        assert_eq!(before_epoch.timestamp_subsec_nanos(), 999_999_900);
        assert_eq!(before_epoch.format("%Y%m%d").to_string(), "19691231");
        let earlier = system_time_utc(UNIX_EPOCH - Duration::from_millis(1500)).unwrap();
        assert_eq!(earlier.timestamp(), -2);
        assert_eq!(earlier.timestamp_subsec_nanos(), 500_000_000);
        let after_epoch = system_time_utc(UNIX_EPOCH + Duration::from_nanos(100)).unwrap();
        assert_eq!(after_epoch.timestamp(), 0);
        assert_eq!(after_epoch.timestamp_subsec_nanos(), 100);
    }

    #[test]
    fn unrepresentable_modified_time_returns_none() {
        if let Some(time) = UNIX_EPOCH.checked_add(Duration::from_secs(i64::MAX as u64)) {
            assert!(system_time_utc(time).is_none());
            assert!(media_date_from_modified(time).is_none());
        }
    }
}
