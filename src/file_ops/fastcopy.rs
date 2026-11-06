//! Optional Windows copy engine. FastCopy only writes to an owned staging
//! directory; Rust retains responsibility for publication and source deletion.
use super::CopyOptions;
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    ERROR_INVALID_PARAMETER, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, MoveFileExW};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAccountingInformation,
    JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
    RRF_SUBKEY_WOW6432KEY, RRF_SUBKEY_WOW6464KEY, RegGetValueW,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, OpenProcess, OpenThread, PROCESS_QUERY_LIMITED_INFORMATION,
    ResumeThread, SYNCHRONIZATION_SYNCHRONIZE, THREAD_SUSPEND_RESUME, WaitForSingleObject,
};

pub(super) fn detect() -> Option<PathBuf> {
    detect_with(|key| env::var_os(key), registered_paths)
}

fn detect_with(
    variable: impl Fn(&str) -> Option<OsString>,
    registered: impl FnOnce() -> Vec<PathBuf>,
) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = variable("FOLDER_FASTCOPY") {
        candidates.push(PathBuf::from(path));
    }
    candidates.extend(registered());
    for key in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(root) = variable(key) {
            candidates.push(PathBuf::from(root).join("FastCopy/FastCopy.exe"));
        }
    }
    if let Some(root) = variable("LOCALAPPDATA") {
        let root = PathBuf::from(root);
        candidates.push(root.join("FastCopy/FastCopy.exe"));
        candidates.push(root.join("Programs/FastCopy/FastCopy.exe"));
    }
    if let Some(paths) = variable("PATH") {
        candidates.extend(env::split_paths(&paths).map(|dir| dir.join("FastCopy.exe")));
    }
    // Never search the working/media directory through empty or relative PATH
    // entries. Launch the resolved .exe directly, without a shell or a shim.
    candidates.into_iter().find(|path| {
        path.is_absolute()
            && path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
            && path.is_file()
    })
}

fn registered_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for view in [RRF_SUBKEY_WOW6464KEY, RRF_SUBKEY_WOW6432KEY] {
            if let Some(value) = registry_string(
                root,
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\FastCopy.exe",
                "",
                view,
            ) {
                paths.push(PathBuf::from(value));
            }
            let key = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\FastCopy";
            if let Some(value) = registry_string(root, key, "InstallLocation", view) {
                paths.push(PathBuf::from(value).join("FastCopy.exe"));
            }
            if let Some(value) = registry_string(root, key, "DisplayIcon", view) {
                // DisplayIcon is a path with an optional icon index, not a
                // command line. Do not execute an uninstall string.
                let value = value.to_string_lossy();
                let path = value
                    .rsplit_once(',')
                    .filter(|(_, index)| index.trim().parse::<i32>().is_ok())
                    .map_or(value.as_ref(), |(path, _)| path);
                if let Some(parent) = Path::new(path.trim().trim_matches('"')).parent() {
                    paths.push(parent.join("FastCopy.exe"));
                }
            }
        }
    }
    paths
}

fn registry_string(root: HKEY, key: &str, value: &str, view: u32) -> Option<OsString> {
    let key = wide(OsStr::new(key)).ok()?;
    let value = wide(OsStr::new(value)).ok()?;
    let mut buffer = vec![0_u16; 32768];
    let mut bytes = (buffer.len() * 2) as u32;
    let result = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | view,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if result != 0 || bytes < 2 || bytes as usize > buffer.len() * 2 {
        return None;
    }
    let end = buffer[..bytes as usize / 2].iter().position(|&c| c == 0)?;
    Some(OsString::from_wide(&buffer[..end]))
}

pub(super) fn copy(
    source: &Path,
    destination: &Path,
    executable: &Path,
    options: CopyOptions,
) -> io::Result<()> {
    copy_cancellable(
        source,
        destination,
        executable,
        options,
        &AtomicBool::new(false),
    )
}

pub(super) fn copy_cancellable(
    source: &Path,
    destination: &Path,
    executable: &Path,
    options: CopyOptions,
    cancelled: &AtomicBool,
) -> io::Result<()> {
    copy_with_cancellable(
        source,
        destination,
        options,
        cancelled,
        |source, staging, length| {
            // At least five minutes, plus one second per MiB for large/slow media.
            let timeout = Duration::from_secs(300 + length / (1024 * 1024));
            run_command(
                &mut command(executable, source, staging, options.verify_hash),
                timeout,
                cancelled,
            )
        },
    )
}

#[cfg(test)]
fn copy_with(
    source: &Path,
    destination: &Path,
    options: CopyOptions,
    run: impl FnOnce(&Path, &Path, u64) -> io::Result<bool>,
) -> io::Result<()> {
    copy_with_cancellable(source, destination, options, &AtomicBool::new(false), run)
}

fn copy_with_cancellable(
    source: &Path,
    destination: &Path,
    options: CopyOptions,
    cancelled: &AtomicBool,
    run: impl FnOnce(&Path, &Path, u64) -> io::Result<bool>,
) -> io::Result<()> {
    super::check_copy_cancelled(cancelled)?;
    match fs::symlink_metadata(destination) {
        Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    // Keep writers/deleters out while FastCopy reads and verifies the source.
    let input = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(source)?;
    let metadata = input.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "只能复制文件"));
    }
    let source = source.canonicalize()?;
    let parent = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    let name = destination
        .file_name()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let destination = parent.join(name);
    let mut staging = Staging::new(&parent, source.file_name().unwrap())?;
    super::check_copy_cancelled(cancelled)?;
    // A runner must confirm that all writers exited before staging is removed.
    // Keep it on an unconfirmed shutdown (or panic), with its path in the error.
    staging.cleanup = false;
    let result = run(&source, &staging.directory, metadata.len());
    if let Err(error) = &result
        && error
            .get_ref()
            .is_some_and(|inner| inner.is::<CleanupUnconfirmed>())
    {
        return Err(io::Error::other(format!(
            "{error}；已保留临时目录 {}",
            staging.directory.display()
        )));
    }
    staging.cleanup = true;
    let copied = result?;
    super::check_copy_cancelled(cancelled)?;
    if !copied {
        // Only a launch failure permits fallback. A started copy that fails,
        // times out, or produces invalid output must be reported to the caller.
        return super::copy_file_native_cancellable(&source, &destination, options, cancelled);
    }
    let copied = fs::symlink_metadata(&staging.file)?;
    if !copied.is_file() || copied.len() != metadata.len() {
        return Err(io::Error::other("FastCopy 复制后的文件大小与原文件不一致"));
    }
    // FastCopy may have copied a read-only attribute. Clear it on our staging
    // file only, flush the data, then restore the source permissions and times.
    clear_readonly_attribute(&staging.file, copied.permissions())?;
    let output = OpenOptions::new().write(true).open(&staging.file)?;
    let mut times = fs::FileTimes::new();
    if let Ok(modified) = metadata.modified() {
        times = times.set_modified(modified);
    }
    if let Ok(accessed) = metadata.accessed() {
        times = times.set_accessed(accessed);
    }
    output.set_times(times)?;
    output.sync_all()?;
    super::check_copy_cancelled(cancelled)?;
    output.set_permissions(metadata.permissions())?;
    drop(output);
    // Unlike std::fs::rename on Windows, flags=0 refuses an existing target.
    // The staging file is on the destination volume, including exFAT volumes
    // where hard-link publication is unavailable.
    let from = wide(staging.file.as_os_str())?;
    let to = wide(destination.as_os_str())?;
    super::check_copy_cancelled(cancelled)?;
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

// https://fastcopy.jp/help/fastcopy_eng.htm#cmdline
fn command(executable: &Path, source: &Path, staging: &Path, verify_hash: bool) -> Command {
    let mut command = Command::new(executable);
    let mut to = OsString::from("/to=");
    to.push(staging);
    to.push(r"\");
    command
        .args([
            "/cmd=noexist_only",
            "/no_ui",
            "/force_close",
            "/error_stop=FALSE",
            "/force_start",
            "/speed=full",
            if verify_hash {
                "/verify"
            } else {
                "/verify=FALSE"
            },
            "/verifyinfo=FALSE",
            "/postproc=FALSE",
            "/log=FALSE",
            "/filelog=FALSE",
        ])
        .arg(source)
        .arg(to) // FastCopy requires /to= to be the last argument.
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .stdin(Stdio::null())
        .stdout(Stdio::null()) // Never write into the backend's JSON Lines stream.
        .stderr(Stdio::null());
    command
}

fn run_command(
    command: &mut Command,
    timeout: Duration,
    cancelled: &AtomicBool,
) -> io::Result<bool> {
    super::check_copy_cancelled(cancelled)?;
    let job = new_job()?;
    super::check_copy_cancelled(cancelled)?;
    let child = match spawn_suspended(command) {
        Ok(child) => child,
        Err(error) => {
            super::check_copy_cancelled(cancelled)?;
            eprintln!("无法启动 FastCopy，使用内置复制：{error}");
            return Ok(false);
        }
    };
    let mut process = CopyProcess { child, job };
    let result = (|| {
        process.assign_and_resume()?;
        let started = Instant::now();
        loop {
            super::check_copy_cancelled(cancelled)?;
            if let Some(status) = process.child.try_wait()? {
                super::check_copy_cancelled(cancelled)?;
                return if status.success() {
                    Ok(true)
                } else {
                    Err(io::Error::other(format!("FastCopy 复制失败（{status}）")))
                };
            }
            if started.elapsed() >= timeout {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "FastCopy 复制超时"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    })();
    if let Err(cleanup) = process.terminate_and_reap(Duration::from_secs(2)) {
        let operation = result
            .as_ref()
            .err()
            .map_or_else(String::new, |error| format!("{error}；"));
        return Err(io::Error::other(CleanupUnconfirmed(format!(
            "{operation}无法确认 FastCopy 进程已退出：{cleanup}"
        ))));
    }
    result
}

fn spawn_suspended(command: &mut Command) -> io::Result<Child> {
    // A running child can create descendants before AssignProcessToJobObject.
    // Those descendants do not retroactively join the job and can outlive copy
    // cancellation. Keep the initial thread suspended until assignment succeeds.
    command
        .creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED)
        .spawn()
}

fn resume_initial_thread(process_id: u32) -> io::Result<()> {
    // Stable Rust exposes the child process handle but not its initial thread.
    // Before resuming, this newly created process has exactly one thread.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = THREADENTRY32 {
        dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    if unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) } == 0 {
        return Err(io::Error::last_os_error());
    }
    loop {
        if entry.th32OwnerProcessID == process_id {
            let raw = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            let thread = unsafe { OwnedHandle::from_raw_handle(raw) };
            return match unsafe { ResumeThread(thread.as_raw_handle()) } {
                1 => Ok(()),
                u32::MAX => Err(io::Error::last_os_error()),
                _ => Err(io::Error::other("FastCopy 初始线程挂起状态无效")),
            };
        }
        entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        if unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) } == 0 {
            return Err(io::Error::other("无法找到 FastCopy 初始线程"));
        }
    }
}

fn new_job() -> io::Result<OwnedHandle> {
    let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

struct CopyProcess {
    child: Child,
    job: OwnedHandle,
}

impl CopyProcess {
    fn assign_and_resume(&self) -> io::Result<()> {
        if unsafe { AssignProcessToJobObject(self.job.as_raw_handle(), self.child.as_raw_handle()) }
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        resume_initial_thread(self.child.id())
    }

    fn terminate_and_reap(&mut self, timeout: Duration) -> io::Result<()> {
        let started = Instant::now();
        // Job accounting can reach zero before descendant process objects are
        // signaled. Retain their handles before initiating asynchronous teardown.
        let members = seal_and_capture_job_processes(&self.job);
        unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) };
        let _ = self.child.kill(); // Also covers a failed job assignment.
        let members = members?;
        loop {
            let child_exited = self.child.try_wait()?.is_some();
            let members_exited = members.iter().try_fold(true, |exited, process| {
                match unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } {
                    WAIT_OBJECT_0 => Ok(exited),
                    WAIT_TIMEOUT => Ok(false),
                    _ => Err(io::Error::last_os_error()),
                }
            })?;
            // A query failure is not proof of exit: the caller retains staging.
            if active_processes(&self.job)? == 0 && child_exited && members_exited {
                return Ok(());
            }
            if started.elapsed() >= timeout {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "FastCopy 进程清理超时",
                ));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn seal_and_capture_job_processes(job: &OwnedHandle) -> io::Result<Vec<OwnedHandle>> {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    if unsafe {
        QueryInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&mut limits as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // Every live creator itself occupies a slot. Limit one prevents any new
    // descendant from being admitted between this snapshot and termination;
    // existing members remain owned, even when there are already several.
    limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
    limits.BasicLimitInformation.ActiveProcessLimit = 1;
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // Bound memory and cleanup work. An oversized/unreadable list is not proof
    // of exit: still terminate the Job, but retain staging via CleanupUnconfirmed.
    #[repr(C)]
    struct ProcessList {
        assigned: u32,
        count: u32,
        ids: [usize; 1024],
    }
    let mut list = ProcessList {
        assigned: 0,
        count: 0,
        ids: [0; 1024],
    };
    if unsafe {
        QueryInformationJobObject(
            job.as_raw_handle(),
            JobObjectBasicProcessIdList,
            (&mut list as *mut ProcessList).cast(),
            std::mem::size_of_val(&list) as u32,
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if list.count < list.assigned || list.count as usize > list.ids.len() {
        return Err(io::Error::other("FastCopy 进程列表不完整"));
    }
    let mut processes = Vec::new();
    for &pid in &list.ids[..list.count as usize] {
        let pid = u32::try_from(pid).map_err(|_| io::Error::other("FastCopy 进程标识无效"))?;
        let raw = unsafe {
            OpenProcess(
                SYNCHRONIZATION_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            )
        };
        if raw.is_null() {
            let error = io::Error::last_os_error();
            // A process that exited and no longer has a PID has no live writer.
            if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
                continue;
            }
            return Err(error);
        }
        let process = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut member = 0;
        if unsafe { IsProcessInJob(process.as_raw_handle(), job.as_raw_handle(), &mut member) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // Do not wait on an unrelated process if a naturally exited PID was reused.
        if member != 0 {
            processes.push(process);
        }
    }
    Ok(processes)
}

impl Drop for CopyProcess {
    fn drop(&mut self) {
        unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) };
        let _ = self.child.kill();
        // Closing the kill-on-close Job is a final termination request. All
        // waits happen in terminate_and_reap; Drop must never block the worker.
    }
}

#[derive(Debug)]
struct CleanupUnconfirmed(String);

impl std::fmt::Display for CleanupUnconfirmed {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for CleanupUnconfirmed {}

fn active_processes(job: &OwnedHandle) -> io::Result<u32> {
    let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
    if unsafe {
        QueryInformationJobObject(
            job.as_raw_handle(),
            JobObjectBasicAccountingInformation,
            (&mut accounting as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
            std::mem::size_of_val(&accounting) as u32,
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(accounting.ActiveProcesses)
}

struct Staging {
    directory: PathBuf,
    file: PathBuf,
    cleanup: bool,
}

impl Staging {
    fn new(parent: &Path, name: &OsStr) -> io::Result<Self> {
        for _ in 0..10 {
            let mut random = [0_u8; 16];
            getrandom::fill(&mut random).map_err(io::Error::other)?;
            let nonce = u128::from_le_bytes(random);
            let directory = parent.join(format!(".folder-fastcopy-{nonce:032x}"));
            match fs::create_dir(&directory) {
                Ok(()) => {
                    let file = directory.join(name);
                    return Ok(Self {
                        directory,
                        file,
                        cleanup: true,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::other("无法创建 FastCopy 临时目录"))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.cleanup {
            return;
        }
        // FastCopy can rename an output after a verification error. Clean
        // regular files in our unique staging directory, without traversing
        // subdirectories or following a replacement directory/link.
        if fs::symlink_metadata(&self.directory).is_ok_and(|metadata| metadata.file_type().is_dir())
            && let Ok(entries) = fs::read_dir(&self.directory)
        {
            for entry in entries.flatten() {
                if let Ok(metadata) = fs::symlink_metadata(entry.path())
                    && metadata.is_file()
                {
                    let _ = clear_readonly_attribute(&entry.path(), metadata.permissions());
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        let _ = fs::remove_dir(&self.directory);
    }
}

// This module is Windows-only: clearing the read-only attribute does not widen
// Unix write permissions. Callers only pass owned staging or test fixture files.
#[allow(clippy::permissions_set_readonly_false)]
fn clear_readonly_attribute(path: &Path, mut permissions: fs::Permissions) -> io::Result<()> {
    permissions.set_readonly(false);
    fs::set_permissions(path, permissions)
}

fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut encoded: Vec<u16> = value.encode_wide().collect();
    if encoded.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    encoded.push(0);
    Ok(encoded)
}

#[cfg(test)]
mod tests;
