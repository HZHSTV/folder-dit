//! Bounded worker-only supervision for FFmpeg encodes and capability probes.
//!
//! Files replace stdout/stderr pipes: a descendant retaining an inherited output
//! handle cannot strand a reader thread. Every live or retired child reserves one
//! of eight slots; one reaper owns all deferred cleanup. Hardware is serialized.

use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

const MAX_PROCESSES: usize = 8;
const POLL: Duration = Duration::from_millis(20);
const ADMISSION_TIMEOUT: Duration = Duration::from_secs(3);
const REAP_GRACE: Duration = Duration::from_millis(100);
static SEQUENCE: AtomicU64 = AtomicU64::new(0);
static NONCE: OnceLock<u128> = OnceLock::new();
static POOL: OnceLock<Result<Arc<Pool>, String>> = OnceLock::new();

#[derive(Default)]
struct Pool {
    active: AtomicUsize,
    hardware_busy: AtomicBool,
    retired_hardware: AtomicBool,
    retired: Mutex<Vec<Retired>>,
    wake: Condvar,
}

fn pool() -> Result<Arc<Pool>, String> {
    POOL.get_or_init(Pool::start).clone()
}

impl Pool {
    fn start() -> Result<Arc<Self>, String> {
        let pool = Arc::new(Self::default());
        let weak = Arc::downgrade(&pool);
        thread::Builder::new()
            .name("proxy-process-reaper".into())
            .spawn(move || {
                while let Some(pool) = weak.upgrade() {
                    // A test may drop its isolated pool. A bounded empty wait lets
                    // that thread exit too; the production pool lives for the app.
                    let queue = pool.retired.lock().unwrap_or_else(|e| e.into_inner());
                    if queue.is_empty() {
                        #[cfg(not(test))]
                        drop(pool.wake.wait(queue).unwrap_or_else(|e| e.into_inner()));
                        #[cfg(test)]
                        drop(
                            pool.wake
                                .wait_timeout(queue, Duration::from_secs(1))
                                .unwrap_or_else(|e| e.into_inner()),
                        );
                    } else {
                        drop(queue);
                        pool.reap();
                        thread::sleep(POLL);
                    }
                }
            })
            .map_err(|error| format!("无法启动代理进程清理线程：{error}"))?;
        Ok(pool)
    }

    fn reap(&self) {
        let mut pending = {
            let mut queue = self.retired.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *queue)
        };
        pending.retain_mut(|job| !matches!(job.child.try_wait(), Ok(Some(_))));
        self.retired
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend(pending);
    }
}

/// Held until the child actually exits, including during deferred reaping.
/// Unlike a MutexGuard this ownership token can move to the reaper thread.
pub(crate) struct Permit {
    pool: Arc<Pool>,
    hardware: bool,
    retired: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AdmissionError {
    Busy,
    Cancelled,
    Failed(String),
}

impl std::fmt::Display for AdmissionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy => formatter.write_str("代理进程清理仍在进行，请稍后重试"),
            Self::Cancelled => formatter.write_str("代理生成已取消"),
            Self::Failed(error) => formatter.write_str(error),
        }
    }
}

impl Permit {
    pub(crate) fn acquire(cancelled: &AtomicBool, hardware: bool) -> Result<Option<Self>, String> {
        Self::acquire_typed(cancelled, hardware).map_err(|error| error.to_string())
    }

    pub(crate) fn acquire_typed(
        cancelled: &AtomicBool,
        hardware: bool,
    ) -> Result<Option<Self>, AdmissionError> {
        Self::acquire_from(
            pool().map_err(AdmissionError::Failed)?,
            cancelled,
            hardware,
            ADMISSION_TIMEOUT,
        )
    }

    fn acquire_from(
        pool: Arc<Pool>,
        cancelled: &AtomicBool,
        hardware: bool,
        admission_timeout: Duration,
    ) -> Result<Option<Self>, AdmissionError> {
        let started = Instant::now();
        if hardware {
            loop {
                if cancelled.load(Ordering::Acquire) {
                    return Err(AdmissionError::Cancelled);
                }
                // Contention is not hardware failure. Give foreground work a
                // bounded wait, then allow software without negative caching.
                if started.elapsed() >= admission_timeout {
                    return Ok(None);
                }
                // An unreaped hardware child retains its permit. Waiting for it
                // could hang forever, so other workers may use software now.
                if pool.retired_hardware.load(Ordering::Acquire) {
                    return Ok(None);
                }
                if pool
                    .hardware_busy
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    break;
                }
                thread::sleep(POLL);
            }
        }
        loop {
            let error = if cancelled.load(Ordering::Acquire) {
                Some(AdmissionError::Cancelled)
            } else if started.elapsed() >= admission_timeout {
                Some(AdmissionError::Busy)
            } else {
                None
            };
            if let Some(error) = error {
                if hardware {
                    pool.hardware_busy.store(false, Ordering::Release);
                }
                return Err(error);
            }
            if pool
                .active
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                    (count < MAX_PROCESSES).then_some(count + 1)
                })
                .is_ok()
            {
                return Ok(Some(Self {
                    pool,
                    hardware,
                    retired: false,
                }));
            }
            thread::sleep(POLL);
        }
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.pool.active.fetch_sub(1, Ordering::AcqRel);
        if self.hardware {
            if self.retired {
                self.pool.retired_hardware.store(false, Ordering::Release);
            }
            self.pool.hardware_busy.store(false, Ordering::Release);
        }
    }
}

pub(crate) struct Files {
    pub(crate) output: PathBuf,
    stdout: PathBuf,
    stderr: PathBuf,
    owned: [bool; 3],
}

impl Files {
    pub(crate) fn new(base: &Path) -> Result<Self, String> {
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let nonce = NONCE.get_or_init(|| {
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        });
        let name = format!(".folder-encoder-{}-{nonce}-{sequence}", std::process::id());
        let mut files = Self {
            output: base.with_file_name(format!("{name}.ts")),
            stdout: base.with_file_name(format!("{name}.progress")),
            stderr: base.with_file_name(format!("{name}.stderr")),
            owned: [false; 3],
        };
        // Reserve every path before spawning; never truncate an existing file.
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        // Raw frames and diagnostics can contain private project content.
        // Apply permissions at creation, without a world-readable interval.
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        for (index, path) in [&files.output, &files.stdout, &files.stderr]
            .into_iter()
            .enumerate()
        {
            options
                .open(path)
                .map_err(|error| format!("无法创建代理临时文件：{error}"))?;
            files.owned[index] = true;
        }
        Ok(files)
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        for (owned, path) in self
            .owned
            .into_iter()
            .zip([&self.output, &self.stdout, &self.stderr])
        {
            if owned {
                let _ = fs::remove_file(path);
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) wall: Duration,
    pub(crate) stalled: Option<Duration>,
    pub(crate) stdout_bytes: usize,
}

impl Limits {
    pub(crate) fn encode(hardware: bool) -> Self {
        // Two seconds of video should advance quickly. Slow/failed hardware gets
        // a software retry; decoding difficult sources has a larger finite budget.
        Self {
            wall: Duration::from_secs(if hardware { 30 } else { 180 }),
            stalled: Some(Duration::from_secs(if hardware { 5 } else { 60 })),
            stdout_bytes: 256 * 1024,
        }
    }
}

pub(crate) struct Completed {
    pub(crate) status: ExitStatus,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
    pub(crate) files: Files,
    _permit: Permit,
}

struct Retired {
    child: Child,
    _files: Files,
    _permit: Permit,
}

struct Running<'a> {
    slot: &'a Mutex<Option<Child>>,
    id: Option<u32>,
    files: Option<Files>,
    permit: Option<Permit>,
}

impl<'a> Running<'a> {
    fn spawn(
        mut command: Command,
        files: Files,
        permit: Permit,
        cancelled: &AtomicBool,
        slot: &'a Mutex<Option<Child>>,
    ) -> Result<Self, String> {
        command
            .stdin(Stdio::null())
            .stdout(
                File::options()
                    .write(true)
                    .open(&files.stdout)
                    .map_err(|e| e.to_string())?,
            )
            .stderr(
                File::options()
                    .write(true)
                    .open(&files.stderr)
                    .map_err(|e| e.to_string())?,
            );
        if slot.lock().map_err(|_| "代理进程锁已失效")?.is_some() {
            return Err("代理进程仍在运行".into());
        }
        check_cancelled(cancelled)?;
        let child = command
            .spawn()
            .map_err(|error| format!("无法启动媒体进程：{error}"))?;
        let id = child.id();
        let mut current = slot.lock().unwrap_or_else(|e| e.into_inner());
        if current.is_some() {
            drop(current);
            retire_or_reap(child, files, permit);
            return Err("代理进程仍在运行".into());
        }
        *current = Some(child);
        Ok(Self {
            slot,
            id: Some(id),
            files: Some(files),
            permit: Some(permit),
        })
    }

    fn poll(&mut self) -> Result<Option<ExitStatus>, String> {
        let id = self.id.ok_or("代理进程已退出")?;
        let mut current = self.slot.lock().map_err(|_| "代理进程锁已失效")?;
        let child = current
            .as_mut()
            .filter(|child| child.id() == id)
            .ok_or("代理进程已被移除")?;
        let status = child
            .try_wait()
            .map_err(|error| format!("无法等待媒体进程：{error}"))?;
        if status.is_some() {
            current.take();
            self.id = None;
        }
        Ok(status)
    }
}

/// Tail a bounded raw-video file instead of blocking on a child-owned pipe.
/// A stalled driver or inherited descriptor must not strand playback/cleanup.
pub(crate) struct FrameOutput<'a> {
    // Close our read handle before Running removes or retires the files.
    reader: File,
    running: Running<'a>,
    cancelled: &'a AtomicBool,
    status: Option<ExitStatus>,
    max_bytes: u64,
    consumed: u64,
}

impl<'a> FrameOutput<'a> {
    pub(crate) fn spawn(
        command: Command,
        files: Files,
        permit: Permit,
        cancelled: &'a AtomicBool,
        slot: &'a Mutex<Option<Child>>,
        max_bytes: u64,
    ) -> Result<Self, String> {
        let reader = File::open(&files.stdout).map_err(|e| e.to_string())?;
        let running = Running::spawn(command, files, permit, cancelled, slot)?;
        Ok(Self {
            reader,
            running,
            cancelled,
            status: None,
            max_bytes,
            consumed: 0,
        })
    }

    pub(crate) fn poll(&mut self) -> Result<bool, String> {
        check_cancelled(self.cancelled)?;
        if self.status.is_none() {
            self.status = self.running.poll()?;
        }
        let files = self.running.files.as_ref().unwrap();
        let output_bytes = self.reader.metadata().map_err(|e| e.to_string())?.len();
        if output_bytes > self.max_bytes {
            return Err("代理解码输出超过限制".into());
        }
        if fs::metadata(&files.stderr)
            .map_err(|e| e.to_string())?
            .len()
            > 64 * 1024
        {
            return Err("代理解码日志超过限制".into());
        }
        if let Some(status) = self.status {
            if !status.success() {
                let stderr = read_bounded(&files.stderr, 64 * 1024)?;
                return Err(format!(
                    "代理解码失败：{status} {}",
                    String::from_utf8_lossy(&stderr).trim()
                ));
            }
            if output_bytes != self.max_bytes {
                return Err("代理解码提前结束，视频帧不完整".into());
            }
            // The complete raw chunk is validated and the child has exited.
            // Paused playback may retain frames without reserving a GPU/slot.
            self.running.permit.take();
        }
        Ok(self.status.is_some())
    }

    pub(crate) fn read_frame(
        &mut self,
        buffer: &mut [u8],
        timeout: Duration,
    ) -> Result<(), String> {
        let started = Instant::now();
        self.read_frame_with_clock(buffer, timeout, &|| started.elapsed())
    }

    pub(crate) fn read_frame_with_clock(
        &mut self,
        buffer: &mut [u8],
        timeout: Duration,
        elapsed: &dyn Fn() -> Duration,
    ) -> Result<(), String> {
        let end = self
            .consumed
            .checked_add(buffer.len() as u64)
            .ok_or("代理帧大小无效")?;
        if end > self.max_bytes {
            return Err("代理帧超出视频分块范围".into());
        }
        let started = elapsed();
        let mut filled = 0;
        while filled < buffer.len() {
            self.poll()?;
            let count = self
                .reader
                .read(&mut buffer[filled..])
                .map_err(|e| e.to_string())?;
            filled += count;
            if filled == buffer.len() {
                self.consumed = end;
                return Ok(());
            }
            if count == 0 && self.status.is_some() {
                return Err("代理解码提前结束，视频帧不完整".into());
            }
            // A partial frame does not reset the deadline. The caller's clock
            // also excludes a pause that starts while this read is in progress.
            if elapsed().saturating_sub(started) >= timeout {
                return Err("代理帧解码超时".into());
            }
            if count == 0 {
                thread::sleep(POLL);
            }
        }
        Ok(())
    }

    pub(crate) fn finish(&mut self, timeout: Duration) -> Result<(), String> {
        let started = Instant::now();
        self.finish_with_clock(timeout, &|| started.elapsed())
    }

    pub(crate) fn finish_with_clock(
        &mut self,
        timeout: Duration,
        elapsed: &dyn Fn() -> Duration,
    ) -> Result<(), String> {
        let started = elapsed();
        loop {
            self.poll()?;
            if self.status.is_some() {
                return Ok(());
            }
            if elapsed().saturating_sub(started) >= timeout {
                return Err("代理解码进程退出超时".into());
            }
            thread::sleep(POLL);
        }
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        let child = self.id.and_then(|id| {
            let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            if slot.as_ref().is_some_and(|child| child.id() == id) {
                slot.take()
            } else {
                None
            }
        });
        if let Some(child) = child {
            retire_or_reap(
                child,
                self.files.take().unwrap(),
                self.permit.take().unwrap(),
            );
        }
    }
}

fn retire_or_reap(mut child: Child, files: Files, permit: Permit) {
    let _ = child.kill();
    let started = Instant::now();
    loop {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        if started.elapsed() >= REAP_GRACE {
            break;
        }
        thread::sleep(POLL);
    }
    defer(child, files, permit);
}

fn defer(child: Child, files: Files, mut permit: Permit) {
    // Keep both the paths and admission slot until try_wait confirms exit. A
    // stuck driver may not honor kill promptly; foreground callers never wait.
    if permit.hardware {
        permit.retired = true;
        permit.pool.retired_hardware.store(true, Ordering::Release);
    }
    let pool = Arc::clone(&permit.pool);
    pool.retired
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(Retired {
            child,
            _files: files,
            _permit: permit,
        });
    pool.wake.notify_one();
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) {
        Err("代理生成已取消".into())
    } else {
        Ok(())
    }
}

fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    if file.metadata().map_err(|error| error.to_string())?.len() > limit as u64 {
        return Err("代理编码输出超过限制".into());
    }
    let mut data = Vec::new();
    (&mut file)
        .take(limit as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|error| error.to_string())?;
    if data.len() > limit {
        return Err("代理编码输出超过限制".into());
    }
    Ok(data)
}

/// Retain raw output for Completed, but read each byte only once. This is also
/// used for binary thumbnail output, so capturing never assumes UTF-8 or lines.
struct OutputCapture {
    reader: File,
    bytes: Vec<u8>,
    limit: usize,
}

impl OutputCapture {
    fn open(path: &Path, limit: usize) -> Result<Self, String> {
        Ok(Self {
            reader: File::open(path).map_err(|error| error.to_string())?,
            bytes: Vec::new(),
            limit,
        })
    }

    fn read_new(&mut self) -> Result<&[u8], String> {
        let length = self
            .reader
            .metadata()
            .map_err(|error| error.to_string())?
            .len();
        if length > self.limit as u64 {
            return Err("代理编码输出超过限制".into());
        }
        if length < self.bytes.len() as u64 {
            return Err("代理编码输出被截断".into());
        }
        let previous = self.bytes.len();
        let remaining = self.limit.saturating_sub(previous) as u64;
        (&mut self.reader)
            .take(remaining.saturating_add(1))
            .read_to_end(&mut self.bytes)
            .map_err(|error| error.to_string())?;
        if self.bytes.len() > self.limit {
            return Err("代理编码输出超过限制".into());
        }
        Ok(&self.bytes[previous..])
    }
}

/// Only complete, bounded progress records can advance the stall timer.
/// Oversized or binary lines never grow parser state with the raw output log.
#[derive(Default)]
struct Progress {
    current: (u64, u64),
    partial: Vec<u8>,
    discarding: bool,
}

impl Progress {
    const MAX_LINE: usize = 256;

    fn append(&mut self, bytes: &[u8]) -> (u64, u64) {
        for segment in bytes.split_inclusive(|byte| *byte == b'\n') {
            let complete = segment.last() == Some(&b'\n');
            let line = if complete {
                &segment[..segment.len() - 1]
            } else {
                segment
            };
            if !self.discarding {
                if self.partial.len().saturating_add(line.len()) > Self::MAX_LINE {
                    self.partial.clear();
                    self.discarding = true;
                } else {
                    self.partial.extend_from_slice(line);
                }
            }
            if complete {
                if !self.discarding {
                    self.finish_line();
                }
                self.partial.clear();
                self.discarding = false;
            }
        }
        self.current
    }

    fn finish_line(&mut self) {
        let Ok(line) = std::str::from_utf8(&self.partial) else {
            return;
        };
        let line = line.trim();
        if let Some(value) = line
            .strip_prefix("frame=")
            .and_then(|value| value.trim().parse::<u64>().ok())
        {
            self.current.0 = self.current.0.max(value);
        }
        if let Some(value) = line
            .strip_prefix("out_time_us=")
            .and_then(|value| value.trim().parse::<u64>().ok())
        {
            self.current.1 = self.current.1.max(value);
        }
    }
}

pub(crate) fn run(
    command: Command,
    files: Files,
    permit: Permit,
    cancelled: &AtomicBool,
    slot: &Mutex<Option<Child>>,
    limits: Limits,
    on_failure: impl FnOnce(),
) -> Result<Completed, String> {
    run_captured(
        command,
        (files, permit),
        cancelled,
        slot,
        limits,
        64 * 1024,
        on_failure,
    )
}

/// Package updates can emit long warnings on stderr. Keep the larger budget
/// local to setup and use the same admission, cancellation and reaper as media.
pub(crate) fn run_installer(command: Command, cancelled: &AtomicBool) -> Result<Completed, String> {
    const STREAM_LIMIT: usize = 1024 * 1024;
    let permit = Permit::acquire(cancelled, false)?.ok_or("No installer process slot")?;
    let files = Files::new(&std::env::temp_dir().join("folder-tool-install"))?;
    run_captured(
        command,
        (files, permit),
        cancelled,
        &Mutex::new(None),
        Limits {
            wall: Duration::from_secs(600),
            stalled: None,
            stdout_bytes: STREAM_LIMIT,
        },
        STREAM_LIMIT,
        || {},
    )
}

fn run_captured(
    mut command: Command,
    (files, permit): (Files, Permit),
    cancelled: &AtomicBool,
    slot: &Mutex<Option<Child>>,
    limits: Limits,
    stderr_bytes: usize,
    on_failure: impl FnOnce(),
) -> Result<Completed, String> {
    let mut running = Running {
        slot,
        id: None,
        files: Some(files),
        permit: Some(permit),
    };
    let result = (|| {
        let files = running.files.as_ref().unwrap();
        let mut stdout = OutputCapture::open(&files.stdout, limits.stdout_bytes)?;
        let mut stderr = OutputCapture::open(&files.stderr, stderr_bytes)?;
        command
            .stdin(Stdio::null())
            .stdout(
                File::options()
                    .write(true)
                    .open(&files.stdout)
                    .map_err(|e| e.to_string())?,
            )
            .stderr(
                File::options()
                    .write(true)
                    .open(&files.stderr)
                    .map_err(|e| e.to_string())?,
            );
        {
            let current = slot.lock().map_err(|_| "代理进程锁已失效")?;
            if current.is_some() {
                return Err("代理编码进程仍在运行".into());
            }
        }
        check_cancelled(cancelled)?;
        // spawn and all kill/reap/file I/O happen outside the shared child lock.
        let child = command
            .spawn()
            .map_err(|error| format!("无法启动代理编码：{error}"))?;
        let id = child.id();
        {
            let mut current = slot.lock().unwrap_or_else(|e| e.into_inner());
            if current.is_some() {
                drop(current);
                drop(stdout);
                drop(stderr);
                retire_or_reap(
                    child,
                    running.files.take().unwrap(),
                    running.permit.take().unwrap(),
                );
                return Err("代理编码进程仍在运行".into());
            }
            *current = Some(child);
        }
        running.id = Some(id);
        let started = Instant::now();
        let mut advanced = started;
        let mut last_progress = (0, 0);
        let mut progress = Progress::default();
        loop {
            check_cancelled(cancelled)?;
            let status = {
                let mut current = slot.lock().map_err(|_| "代理进程锁已失效")?;
                let child = current
                    .as_mut()
                    .filter(|child| child.id() == id)
                    .ok_or("代理编码进程已被移除")?;
                let status = child
                    .try_wait()
                    .map_err(|error| format!("无法等待代理编码：{error}"))?;
                if status.is_some() {
                    current.take();
                    running.id = None;
                }
                status
            };
            let appended = stdout.read_new()?;
            let current = if limits.stalled.is_some() {
                progress.append(appended)
            } else {
                last_progress
            };
            stderr.read_new()?;
            check_cancelled(cancelled)?;
            if let Some(status) = status {
                return Ok(Completed {
                    status,
                    stdout: stdout.bytes,
                    stderr: stderr.bytes,
                    files: running.files.take().unwrap(),
                    _permit: running.permit.take().unwrap(),
                });
            }
            if current.0 > last_progress.0 || current.1 > last_progress.1 {
                advanced = Instant::now();
                last_progress = current;
            }
            if started.elapsed() >= limits.wall
                || limits
                    .stalled
                    .is_some_and(|limit| advanced.elapsed() >= limit)
            {
                return Err("代理编码超时".into());
            }
            thread::sleep(POLL);
        }
    })();
    // Quarantine before releasing the hardware permit: a worker that already
    // fetched the candidate list must see failure when it acquires that permit.
    if !cancelled.load(Ordering::Acquire)
        && result.as_ref().map_or(true, |done| !done.status.success())
    {
        on_failure();
    }
    result
}

#[cfg(all(test, unix))]
pub(crate) fn isolated_admission() -> impl Fn(&AtomicBool, bool) -> Result<Option<Permit>, String> {
    let admit = isolated_typed_admission(ADMISSION_TIMEOUT);
    move |cancelled, hardware| admit(cancelled, hardware).map_err(|error| error.to_string())
}

#[cfg(all(test, unix))]
pub(crate) fn isolated_typed_admission(
    timeout: Duration,
) -> impl Fn(&AtomicBool, bool) -> Result<Option<Permit>, AdmissionError> {
    let pool = Pool::start().unwrap();
    move |cancelled, hardware| Permit::acquire_from(Arc::clone(&pool), cancelled, hardware, timeout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_progress_waits_for_complete_lines_and_monotonic_counters() {
        let mut progress = Progress::default();
        assert_eq!(progress.append(b"fra"), (0, 0));
        assert_eq!(progress.append(b"me= 1"), (0, 0));
        assert_eq!(progress.append(b"\nout_time_"), (1, 0));
        assert_eq!(progress.append(b"us=20\n"), (1, 20));
        assert_eq!(
            progress.append(b"frame=1\nout_time_us=19\nframe=-2\nout_time_us=N/A\n"),
            (1, 20)
        );
        assert_eq!(progress.append(b"frame=3"), (1, 20));
        assert_eq!(progress.append(b"\r\n"), (3, 20));
        assert_eq!(progress.append(b"frame=18446744073709551616\n"), (3, 20));
        assert_eq!(progress.append(b""), (3, 20));
    }

    #[test]
    fn incremental_progress_discards_oversized_and_binary_records() {
        let mut progress = Progress::default();
        assert_eq!(progress.append(b"frame=2\n"), (2, 0));
        assert_eq!(progress.append(&vec![b'x'; 64 * 1024]), (2, 0));
        assert!(progress.partial.len() <= Progress::MAX_LINE);
        assert_eq!(progress.append(b"frame=999\n"), (2, 0));
        assert_eq!(progress.append(b"\xffframe=999\n"), (2, 0));
        assert_eq!(progress.append(b"out_time_us=40\nframe=4\n"), (4, 40));
        assert!(progress.partial.is_empty());
        assert!(!progress.discarding);
    }

    #[test]
    fn long_progress_log_is_read_once_and_empty_polls_have_no_history() {
        use std::io::Write;

        let files = Files::new(&std::env::temp_dir().join("folder-progress-test")).unwrap();
        let mut writer = OpenOptions::new().append(true).open(&files.stdout).unwrap();
        let mut capture = OutputCapture::open(&files.stdout, 2 * 1024 * 1024).unwrap();
        let mut progress = Progress::default();
        let mut expected = Vec::new();
        let mut bytes_processed = 0;
        for batch in 0..64 {
            let text: String = (batch * 128 + 1..=(batch + 1) * 128)
                .map(|frame| format!("frame={frame}\nout_time_us={}\n", frame * 1000))
                .collect();
            writer.write_all(text.as_bytes()).unwrap();
            expected.extend_from_slice(text.as_bytes());
            let appended = capture.read_new().unwrap();
            assert_eq!(appended, text.as_bytes());
            bytes_processed += appended.len();
            let frame = (batch + 1) * 128;
            assert_eq!(progress.append(appended), (frame, frame * 1000));
            for _ in 0..4 {
                let appended = capture.read_new().unwrap();
                assert!(appended.is_empty());
                assert_eq!(progress.append(appended), (frame, frame * 1000));
            }
        }
        assert_eq!(bytes_processed, expected.len());
        assert_eq!(capture.bytes, expected);
    }

    #[test]
    fn incremental_capture_limits_total_output_and_rejects_truncation() {
        use std::io::Write;

        for truncate in [false, true] {
            let files = Files::new(&std::env::temp_dir().join("folder-output-test")).unwrap();
            let mut writer = OpenOptions::new().write(true).open(&files.stdout).unwrap();
            let mut capture = OutputCapture::open(&files.stdout, 4).unwrap();
            writer.write_all(b"ab").unwrap();
            assert_eq!(capture.read_new().unwrap(), b"ab");
            writer.write_all(b"cd").unwrap();
            assert_eq!(capture.read_new().unwrap(), b"cd");
            assert!(capture.read_new().unwrap().is_empty());
            let expected = if truncate {
                writer.set_len(0).unwrap();
                "截断"
            } else {
                writer.write_all(b"e").unwrap();
                "超过限制"
            };
            assert!(capture.read_new().unwrap_err().contains(expected));
            assert_eq!(capture.bytes, b"abcd");
        }
    }

    #[test]
    fn hardware_contention_is_bounded_and_waiting_does_not_consume_process_slots() {
        let pool = Arc::new(Pool::default());
        let cancel = AtomicBool::new(false);
        let first = Permit::acquire_from(Arc::clone(&pool), &cancel, true, Duration::from_secs(1))
            .unwrap()
            .unwrap();
        let started = Instant::now();
        assert!(
            Permit::acquire_from(Arc::clone(&pool), &cancel, true, Duration::from_millis(60))
                .unwrap()
                .is_none()
        );
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(pool.active.load(Ordering::Acquire), 1);
        let queued_cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&queued_cancel);
        let worker_pool = Arc::clone(&pool);
        let waiter = thread::spawn(move || {
            Permit::acquire_from(worker_pool, &worker_cancel, true, Duration::from_secs(10))
        });
        thread::sleep(POLL * 2);
        assert_eq!(pool.active.load(Ordering::Acquire), 1);
        queued_cancel.store(true, Ordering::Release);
        assert!(matches!(
            waiter.join().unwrap(),
            Err(AdmissionError::Cancelled)
        ));
        cancel.store(true, Ordering::Release);
        assert!(matches!(
            Permit::acquire_from(Arc::clone(&pool), &cancel, true, Duration::from_secs(10)),
            Err(AdmissionError::Cancelled)
        ));
        drop(first);
        assert!(!pool.hardware_busy.load(Ordering::Acquire));
        assert_eq!(pool.active.load(Ordering::Acquire), 0);
    }

    #[test]
    fn fixed_process_capacity_rejects_more_work_and_recovers_when_released() {
        let pool = Arc::new(Pool::default());
        let cancel = AtomicBool::new(false);
        let permits: Vec<_> = (0..MAX_PROCESSES)
            .map(|_| {
                Permit::acquire_from(Arc::clone(&pool), &cancel, false, Duration::from_secs(1))
                    .unwrap()
                    .unwrap()
            })
            .collect();
        let started = Instant::now();
        assert!(matches!(
            Permit::acquire_from(Arc::clone(&pool), &cancel, true, Duration::from_millis(60)),
            Err(AdmissionError::Busy)
        ));
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(!pool.hardware_busy.load(Ordering::Acquire));
        assert_eq!(pool.active.load(Ordering::Acquire), MAX_PROCESSES);
        drop(permits);
        assert!(
            Permit::acquire_from(pool, &cancel, false, Duration::from_secs(1))
                .unwrap()
                .is_some()
        );
    }

    #[cfg(unix)]
    mod process_tests {
        use super::*;

        struct Fixture(PathBuf);
        impl Fixture {
            fn new() -> Self {
                let path = std::env::temp_dir().join(format!(
                    "folder-process-test-{}-{}",
                    std::process::id(),
                    SEQUENCE.fetch_add(1, Ordering::Relaxed)
                ));
                fs::create_dir(&path).unwrap();
                Self(path)
            }
            fn files(&self) -> Files {
                Files::new(&self.0.join("attempt")).unwrap()
            }
        }
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        #[test]
        fn temporary_media_and_logs_are_private_from_creation() {
            use std::os::unix::fs::PermissionsExt;

            let fixture = Fixture::new();
            let files = fixture.files();
            for path in [&files.output, &files.stdout, &files.stderr] {
                let mode = fs::metadata(path).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600, "temporary file is not private: {path:?}");
            }
        }

        fn shell(script: &str) -> Command {
            let mut command = Command::new("sh");
            command.args(["-c", script]);
            command
        }
        fn permit() -> Permit {
            Permit::acquire_from(
                Arc::new(Pool::default()),
                &AtomicBool::new(false),
                false,
                Duration::from_secs(1),
            )
            .unwrap()
            .unwrap()
        }
        fn limits(wall: u64, stalled: Option<u64>) -> Limits {
            Limits {
                wall: Duration::from_millis(wall),
                stalled: stalled.map(Duration::from_millis),
                stdout_bytes: 1024,
            }
        }

        #[test]
        fn frame_read_and_decoder_exit_have_bounded_deadlines() {
            for (script, complete_frame) in [
                ("printf ab; exec sleep 30", false),
                ("printf abcd; exec sleep 30", true),
            ] {
                let fixture = Fixture::new();
                let cancel = AtomicBool::new(false);
                let slot = Mutex::new(None);
                let started = Instant::now();
                let mut output =
                    FrameOutput::spawn(shell(script), fixture.files(), permit(), &cancel, &slot, 4)
                        .unwrap();
                let read = output.read_frame(&mut [0; 4], Duration::from_millis(150));
                let error = if complete_frame {
                    read.unwrap();
                    output.finish(Duration::from_millis(150)).unwrap_err()
                } else {
                    read.unwrap_err()
                };
                assert!(error.contains("超时"), "{error}");
                drop(output);
                assert!(started.elapsed() < Duration::from_secs(2));
                assert!(slot.lock().unwrap().is_none());
                assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 0);
            }
        }

        #[test]
        fn stalled_frame_read_observes_cancellation_without_pipe_eof() {
            let fixture = Fixture::new();
            let cancel = AtomicBool::new(false);
            let slot = Mutex::new(None);
            thread::scope(|scope| {
                let worker = scope.spawn(|| {
                    let mut output = FrameOutput::spawn(
                        shell("exec sleep 30"),
                        fixture.files(),
                        permit(),
                        &cancel,
                        &slot,
                        4,
                    )
                    .unwrap();
                    output.read_frame(&mut [0; 4], Duration::from_secs(30))
                });
                let deadline = Instant::now() + Duration::from_secs(2);
                while slot.lock().unwrap().is_none() {
                    assert!(Instant::now() < deadline);
                    thread::sleep(POLL);
                }
                let started = Instant::now();
                cancel.store(true, Ordering::Release);
                assert!(worker.join().unwrap().unwrap_err().contains("取消"));
                assert!(started.elapsed() < Duration::from_secs(1));
            });
            assert!(slot.lock().unwrap().is_none());
            assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 0);
        }

        #[test]
        fn frame_output_preserves_partial_reads_and_does_not_time_out_while_paused() {
            let fixture = Fixture::new();
            let cancel = AtomicBool::new(false);
            let slot = Mutex::new(None);
            let mut output = FrameOutput::spawn(
                shell("printf ab; sleep 0.05; printf cdefgh"),
                fixture.files(),
                permit(),
                &cancel,
                &slot,
                8,
            )
            .unwrap();
            let mut frame = [0; 4];
            output
                .read_frame(&mut frame, Duration::from_secs(2))
                .unwrap();
            assert_eq!(&frame, b"abcd");
            thread::sleep(Duration::from_millis(100));
            output
                .read_frame(&mut frame, Duration::from_millis(50))
                .unwrap();
            assert_eq!(&frame, b"efgh");
            output.finish(Duration::from_secs(1)).unwrap();
        }

        #[test]
        fn pause_during_partial_frame_read_suspends_its_deadline() {
            use std::io::Write;

            let fixture = Fixture::new();
            let cancel = AtomicBool::new(false);
            let slot = Mutex::new(None);
            let files = fixture.files();
            let stdout = files.stdout.clone();
            fs::write(&stdout, b"ab").unwrap();
            let output =
                FrameOutput::spawn(shell("exec sleep 30"), files, permit(), &cancel, &slot, 4)
                    .unwrap();
            let clock_ms = AtomicU64::new(0);
            let clock_calls = AtomicUsize::new(0);
            let (entered_sender, entered) = std::sync::mpsc::channel();
            let (done_sender, done) = std::sync::mpsc::channel();
            thread::scope(|scope| {
                let worker = scope.spawn(|| {
                    let mut output = output;
                    let mut frame = [0; 4];
                    let result = output.read_frame_with_clock(
                        &mut frame,
                        Duration::from_millis(100),
                        &|| {
                            if clock_calls.fetch_add(1, Ordering::Relaxed) == 1 {
                                let _ = entered_sender.send(());
                            }
                            Duration::from_millis(clock_ms.load(Ordering::Acquire))
                        },
                    );
                    drop(output);
                    let _ = done_sender.send((result, frame));
                });
                let reached_partial_frame = entered.recv_timeout(Duration::from_secs(2));
                // Freeze the active-time clock after reading the partial frame,
                // then remain paused longer than the entire frame deadline.
                clock_ms.store(20, Ordering::Release);
                let premature = done.recv_timeout(Duration::from_millis(200));
                let was_pending =
                    matches!(premature, Err(std::sync::mpsc::RecvTimeoutError::Timeout));
                let appended = OpenOptions::new()
                    .append(true)
                    .open(&stdout)
                    .and_then(|mut file| file.write_all(b"cd"));
                let completed = match premature {
                    Ok(result) => Ok(result),
                    Err(_) => done.recv_timeout(Duration::from_secs(2)),
                };
                // Always release a broken read before joining or asserting.
                cancel.store(true, Ordering::Release);
                worker.join().unwrap();
                reached_partial_frame.unwrap();
                appended.unwrap();
                assert!(was_pending, "paused wall time exhausted the frame deadline");
                let (result, frame) = completed.unwrap();
                result.unwrap();
                assert_eq!(&frame, b"abcd");
            });
            assert!(slot.lock().unwrap().is_none());
        }

        #[test]
        fn polling_completed_frames_releases_hardware_before_consumption() {
            let fixture = Fixture::new();
            let cancel = AtomicBool::new(false);
            let slot = Mutex::new(None);
            let pool = Pool::start().unwrap();
            let permit =
                Permit::acquire_from(Arc::clone(&pool), &cancel, true, Duration::from_secs(1))
                    .unwrap()
                    .unwrap();
            let mut output = FrameOutput::spawn(
                shell("printf abcdefgh"),
                fixture.files(),
                permit,
                &cancel,
                &slot,
                8,
            )
            .unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while !output.poll().unwrap() {
                assert!(Instant::now() < deadline);
                thread::sleep(POLL);
            }
            assert_eq!(output.consumed, 0);
            assert_eq!(pool.active.load(Ordering::Acquire), 0);
            assert!(!pool.hardware_busy.load(Ordering::Acquire));
            assert!(slot.lock().unwrap().is_none());
            for expected in [b"abcd", b"efgh"] {
                let mut frame = [0; 4];
                output
                    .read_frame(&mut frame, Duration::from_secs(1))
                    .unwrap();
                assert_eq!(&frame, expected);
            }
        }

        #[test]
        fn frame_output_rejects_truncation_and_oversized_output() {
            for (script, expected) in [("printf ab", "不完整"), ("printf abcdefgh", "超过限制")]
            {
                let fixture = Fixture::new();
                let cancel = AtomicBool::new(false);
                let slot = Mutex::new(None);
                let mut output =
                    FrameOutput::spawn(shell(script), fixture.files(), permit(), &cancel, &slot, 4)
                        .unwrap();
                let result = output
                    .read_frame(&mut [0; 4], Duration::from_secs(2))
                    .and_then(|_| output.finish(Duration::from_secs(2)));
                assert!(result.unwrap_err().contains(expected));
            }
        }

        #[test]
        fn inherited_frame_output_handle_does_not_delay_decoder_exit() {
            let fixture = Fixture::new();
            let cancel = AtomicBool::new(false);
            let slot = Mutex::new(None);
            let pid_file = fixture.0.join("descendant-pid");
            let mut command = shell("sleep 30 & echo $! > \"$DESCENDANT_PID\"; printf abcd");
            command.env("DESCENDANT_PID", &pid_file);
            let mut output =
                FrameOutput::spawn(command, fixture.files(), permit(), &cancel, &slot, 4).unwrap();
            let result = output
                .read_frame(&mut [0; 4], Duration::from_secs(2))
                .and_then(|_| output.finish(Duration::from_secs(1)));
            drop(output);
            if let Ok(pid) = fs::read_to_string(&pid_file) {
                let _ = Command::new("kill").args(["-KILL", pid.trim()]).status();
            }
            result.expect("decoder waited for an inherited output handle to close");
            assert!(slot.lock().unwrap().is_none());
        }

        #[test]
        fn repeated_progress_times_out_and_cleans_child_and_files() {
            for frame in [0, 7] {
                let fixture = Fixture::new();
                let slot = Mutex::new(None);
                let failed = AtomicBool::new(false);
                let script = format!(
                    "while :; do printf 'frame={frame}\nout_time_us={frame}\nprogress=continue\n'; sleep 0.02; done"
                );
                let started = Instant::now();
                let result = run(
                    shell(&script),
                    fixture.files(),
                    permit(),
                    &AtomicBool::new(false),
                    &slot,
                    limits(5000, Some(100)),
                    || {
                        failed.store(true, Ordering::Release);
                    },
                );
                assert!(result.err().unwrap().contains("超时"));
                assert!(started.elapsed() < Duration::from_secs(2));
                assert!(failed.load(Ordering::Acquire));
                assert!(slot.lock().unwrap().is_none());
                assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 0);
            }
        }

        #[test]
        fn completed_binary_stdout_and_stderr_are_preserved_byte_for_byte() {
            let fixture = Fixture::new();
            let source = fixture.0.join("thumbnail.rgb");
            let pixels: Vec<u8> = (0..=255).cycle().take(112 * 63 * 3).collect();
            fs::write(&source, &pixels).unwrap();
            let mut command = shell("cat \"$BINARY\"; printf 'diagnostic\\n' >&2");
            command.env("BINARY", &source);
            let completed = run(
                command,
                fixture.files(),
                permit(),
                &AtomicBool::new(false),
                &Mutex::new(None),
                Limits {
                    wall: Duration::from_secs(5),
                    stalled: None,
                    stdout_bytes: pixels.len(),
                },
                || panic!("valid binary output was rejected"),
            )
            .unwrap();
            assert!(completed.status.success());
            assert_eq!(completed.stdout, pixels);
            assert_eq!(completed.stderr, b"diagnostic\n");
        }

        #[test]
        fn increasing_progress_extends_stall_deadline_but_not_wall_deadline() {
            let fixture = Fixture::new();
            let script = "i=0; while [ $i -lt 10 ]; do i=$((i+1)); printf 'frame=%s\n' $i; sleep 0.08; done; printf 'progress=end\n'";
            let result = run(
                shell(script),
                fixture.files(),
                permit(),
                &AtomicBool::new(false),
                &Mutex::new(None),
                limits(2500, Some(400)),
                || panic!("valid progressing process failed"),
            );
            assert!(result.unwrap().status.success());
            let started = Instant::now();
            let result = run(
                shell(script),
                fixture.files(),
                permit(),
                &AtomicBool::new(false),
                &Mutex::new(None),
                limits(250, Some(400)),
                || {},
            );
            assert!(result.err().unwrap().contains("超时"));
            assert!(started.elapsed() < Duration::from_secs(2));
        }

        #[test]
        fn inherited_output_handles_do_not_delay_completion_and_large_logs_fail() {
            let fixture = Fixture::new();
            let pid_file = fixture.0.join("descendant-pid");
            let mut command =
                shell("sleep 10 & echo $! > \"$DESCENDANT_PID\"; printf 'frame=1\nprogress=end\n'");
            command.env("DESCENDANT_PID", &pid_file);
            let files = fixture.files();
            let cancel = Arc::new(AtomicBool::new(false));
            let worker_cancel = Arc::clone(&cancel);
            let (sender, receiver) = std::sync::mpsc::sync_channel(1);
            let worker = thread::spawn(move || {
                let result = run(
                    command,
                    files,
                    permit(),
                    &worker_cancel,
                    &Mutex::new(None),
                    limits(5000, None),
                    || {},
                );
                let _ = sender.send(result);
            });
            // The descendant holds inherited output for ten seconds. Completion
            // must arrive independently, not merely just before pipe EOF.
            let result = receiver.recv_timeout(Duration::from_secs(2));
            cancel.store(true, Ordering::Release);
            let kill_descendant = || {
                if let Ok(pid) = fs::read_to_string(&pid_file) {
                    let _ = Command::new("kill")
                        .args(["-KILL", pid.trim()])
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                    true
                } else {
                    false
                }
            };
            // Cleanup precedes assertions/join, including the failure path.
            let killed = kill_descendant();
            worker.join().unwrap();
            if !killed {
                kill_descendant();
            }
            assert!(
                result
                    .expect("supervisor waited for descendant output EOF")
                    .unwrap()
                    .status
                    .success()
            );
            for script in [
                "exec head -c 100000 /dev/zero",
                "head -c 100000 /dev/zero >&2; exec sleep 5",
            ] {
                let started = Instant::now();
                let result = run(
                    shell(script),
                    fixture.files(),
                    permit(),
                    &AtomicBool::new(false),
                    &Mutex::new(None),
                    limits(1000, None),
                    || {},
                );
                assert!(result.err().unwrap().contains("超过限制"));
                assert!(started.elapsed() < Duration::from_secs(2));
            }
        }

        #[test]
        fn deferred_child_retains_paths_capacity_and_hardware_until_actual_exit() {
            let fixture = Fixture::new();
            let pool = Arc::new(Pool::default());
            let cancel = AtomicBool::new(false);
            let permit =
                Permit::acquire_from(Arc::clone(&pool), &cancel, true, Duration::from_secs(1))
                    .unwrap()
                    .unwrap();
            let files = fixture.files();
            let output = files.output.clone();
            fs::write(&output, "still owned").unwrap();
            // Inject the pending-retirement state with a live child; do not rely
            // on an OS process being able to ignore SIGKILL.
            let child = shell("exec sleep 5").spawn().unwrap();
            defer(child, files, permit);
            pool.reap();
            assert!(output.exists());
            assert_eq!(pool.active.load(Ordering::Acquire), 1);
            assert!(
                Permit::acquire_from(Arc::clone(&pool), &cancel, true, Duration::from_millis(60))
                    .unwrap()
                    .is_none()
            );
            assert_eq!(pool.retired.lock().unwrap().len(), 1);
            pool.retired.lock().unwrap()[0].child.kill().unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            while pool.active.load(Ordering::Acquire) != 0 {
                assert!(Instant::now() < deadline);
                pool.reap();
                thread::sleep(POLL);
            }
            assert!(!output.exists());
            assert!(!pool.retired_hardware.load(Ordering::Acquire));
            assert!(pool.retired.lock().unwrap().is_empty());
        }

        #[test]
        fn background_reaper_releases_deferred_child_resources_after_exit() {
            let fixture = Fixture::new();
            let pool = Pool::start().unwrap();
            let cancel = AtomicBool::new(false);
            let permit =
                Permit::acquire_from(Arc::clone(&pool), &cancel, true, Duration::from_secs(1))
                    .unwrap()
                    .unwrap();
            let files = fixture.files();
            let paths = [
                files.output.clone(),
                files.stdout.clone(),
                files.stderr.clone(),
            ];
            let mut child = shell("read -r release")
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            // EOF releases the child even if an assertion panics. Keep it alive
            // deterministically while checking ownership, without a sleep race.
            let release = child.stdin.take().unwrap();
            defer(child, files, permit);
            assert!(paths.iter().all(|path| path.exists()));
            assert_eq!(pool.active.load(Ordering::Acquire), 1);
            assert!(pool.hardware_busy.load(Ordering::Acquire));
            assert!(pool.retired_hardware.load(Ordering::Acquire));
            drop(release);

            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let remaining: Vec<_> = paths.iter().filter(|path| path.exists()).collect();
                let active = pool.active.load(Ordering::Acquire);
                let hardware_busy = pool.hardware_busy.load(Ordering::Acquire);
                let retired_hardware = pool.retired_hardware.load(Ordering::Acquire);
                let retired = pool.retired.lock().unwrap().len();
                if remaining.is_empty()
                    && active == 0
                    && !hardware_busy
                    && !retired_hardware
                    && retired == 0
                {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "background reaper did not release resources: paths={remaining:?}, \
                     active={active}, hardware_busy={hardware_busy}, \
                     retired_hardware={retired_hardware}, retired={retired}"
                );
                thread::sleep(POLL);
            }
        }

        #[test]
        fn cancellation_wins_over_timeout_and_does_not_mark_hardware_failed() {
            let fixture = Fixture::new();
            let cancel = Arc::new(AtomicBool::new(false));
            let slot = Arc::new(Mutex::new(None));
            let worker_cancel = Arc::clone(&cancel);
            let worker_slot = Arc::clone(&slot);
            let files = fixture.files();
            let worker = thread::spawn(move || {
                run(
                    shell("exec sleep 5"),
                    files,
                    permit(),
                    &worker_cancel,
                    &worker_slot,
                    limits(1000, Some(500)),
                    || panic!("cancellation quarantined hardware"),
                )
            });
            let deadline = Instant::now() + Duration::from_secs(2);
            while slot.lock().unwrap().is_none() {
                assert!(Instant::now() < deadline);
                thread::sleep(POLL);
            }
            let started = Instant::now();
            cancel.store(true, Ordering::Release);
            assert!(worker.join().unwrap().err().unwrap().contains("取消"));
            assert!(started.elapsed() < Duration::from_secs(1));
            assert!(slot.lock().unwrap().is_none());
        }
    }
}
