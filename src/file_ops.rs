use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Converts an FFprobe ISO-8601 creation time to the product's fixed UTC-08 date.
pub fn media_date_from_capture_time(value: &str) -> Option<String> {
    let (date, time) = value.split_once('T').or_else(|| value.split_once(' '))?;
    let mut date_parts = date.split('-');
    let year = date_parts.next()?.parse::<i64>().ok()?;
    let month = date_parts.next()?.parse::<i64>().ok()?;
    let day = date_parts.next()?.parse::<i64>().ok()?;
    if date_parts.next().is_some() || !valid_date(year, month, day) {
        return None;
    }

    let (time, offset_seconds) =
        if let Some(time) = time.strip_suffix('Z').or_else(|| time.strip_suffix('z')) {
            (time, 0)
        } else if let Some(position) = time.rfind(['+', '-']) {
            let sign = if time.as_bytes()[position] == b'+' {
                1_i64
            } else {
                -1_i64
            };
            let mut offset = time[position + 1..].split(':');
            let hours = offset.next()?.parse::<i64>().ok()?;
            let minutes = offset.next()?.parse::<i64>().ok()?;
            if offset.next().is_some() || hours > 23 || minutes > 59 {
                return None;
            }
            (&time[..position], sign * (hours * 3600 + minutes * 60))
        } else {
            (time, 0)
        };
    let mut time_parts = time.split(':');
    let hour = time_parts.next()?.parse::<i64>().ok()?;
    let minute = time_parts.next()?.parse::<i64>().ok()?;
    let second = time_parts.next()?.split('.').next()?.parse::<i64>().ok()?;
    if time_parts.next().is_some() || hour > 23 || minute > 59 || second > 59 {
        return None;
    }

    let utc_seconds =
        days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second
            - offset_seconds;
    date_from_unix_seconds(utc_seconds - 8 * 3600)
}

pub fn media_date_from_modified(time: SystemTime) -> Option<String> {
    let unix_seconds = match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_secs()).ok()?,
        Err(error) => -i64::try_from(error.duration().as_secs()).ok()?,
    };
    date_from_unix_seconds(unix_seconds - 8 * 3600)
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
    if let Err(link_error) = fs::hard_link(source, destination) {
        if link_error.kind() == std::io::ErrorKind::AlreadyExists {
            return Err(link_error);
        }
        let mut destination_created = false;
        let copy_result = (|| {
            use std::io::{Read, Write};

            let source_metadata = fs::metadata(source)?;
            let mut input = fs::File::open(source)?;
            let mut output = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(destination)?;
            destination_created = true;
            let mut buffer = [0_u8; 1024 * 1024];
            loop {
                let count = input.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                output.write_all(&buffer[..count])?;
            }
            output.set_permissions(source_metadata.permissions())?;
            let mut times = std::fs::FileTimes::new();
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
            Ok::<(), std::io::Error>(())
        })();
        if let Err(error) = copy_result {
            if destination_created {
                let _ = fs::remove_file(destination);
            }
            return Err(error);
        }
    }
    if let Err(error) = fs::remove_file(source) {
        let _ = fs::remove_file(destination);
        return Err(error);
    }
    Ok(())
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

fn days_from_civil(mut year: i64, month: i64, day: i64) -> i64 {
    year -= i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 }.div_euclid(400);
    let year_of_era = year - era * 400;
    let adjusted_month = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * adjusted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn date_from_unix_seconds(seconds: i64) -> Option<String> {
    let days = seconds.div_euclid(86_400);
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    }
    .div_euclid(146_097);
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    Some(format!("{year:04}{month:02}{day:02}"))
}
