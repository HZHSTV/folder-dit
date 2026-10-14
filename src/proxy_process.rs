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

impl Permit {
    pub(crate) fn acquire(cancelled: &AtomicBool, hardware: bool) -> Result<Option<Self>, String> {
        Self::acquire_from(pool()?, cancelled, hardware, ADMISSION_TIMEOUT)
    }

    fn acquire_from(
        pool: Arc<Pool>,
        cancelled: &AtomicBool,
        hardware: bool,
        admission_timeout: Duration,
    ) -> Result<Option<Self>, String> {
        let started = Instant::now();
        if hardware {
            loop {
                check_cancelled(cancelled)?;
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
                Some("代理生成已取消")
            } else if started.elapsed() >= admission_timeout {
                Some("代理进程清理仍在进行，请稍后重试")
            } else {
                None
            };
            if let Some(error) = error {
                if hardware {
                    pool.hardware_busy.store(false, Ordering::Release);
                }
                return Err(error.into());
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
        for (index, path) in [&files.output, &files.stdout, &files.stderr]
            .into_iter()
            .enumerate()
        {
            OpenOptions::new()
                .write(true)
                .create_new(true)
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

fn progress(output: &[u8]) -> (u64, u64) {
    let text = String::from_utf8_lossy(output);
    let mut progress = (0, 0);
    for line in text
        .split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
    {
        let line = line.trim();
        if let Some(value) = line
            .strip_prefix("frame=")
            .and_then(|v| v.trim().parse::<u64>().ok())
        {
            progress.0 = progress.0.max(value);
        }
        if let Some(value) = line
            .strip_prefix("out_time_us=")
            .and_then(|v| v.trim().parse::<u64>().ok())
        {
            progress.1 = progress.1.max(value);
        }
    }
    progress
}

pub(crate) fn run(
    mut command: Command,
    files: Files,
    permit: Permit,
    cancelled: &AtomicBool,
    slot: &Mutex<Option<Child>>,
    limits: Limits,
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
            let files = running.files.as_ref().unwrap();
            let stdout = read_bounded(&files.stdout, limits.stdout_bytes)?;
            let stderr = read_bounded(&files.stderr, 64 * 1024)?;
            check_cancelled(cancelled)?;
            if let Some(status) = status {
                return Ok(Completed {
                    status,
                    stdout,
                    stderr,
                    files: running.files.take().unwrap(),
                    _permit: running.permit.take().unwrap(),
                });
            }
            let current = progress(&stdout);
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

#[cfg(test)]
pub(crate) fn isolated_admission() -> impl Fn(&AtomicBool, bool) -> Result<Option<Permit>, String> {
    let pool = Pool::start().unwrap();
    move |cancelled, hardware| {
        Permit::acquire_from(Arc::clone(&pool), cancelled, hardware, ADMISSION_TIMEOUT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(waiter.join().unwrap().is_err());
        cancel.store(true, Ordering::Release);
        assert!(
            Permit::acquire_from(Arc::clone(&pool), &cancel, true, Duration::from_secs(10))
                .is_err()
        );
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
        assert!(
            Permit::acquire_from(Arc::clone(&pool), &cancel, true, Duration::from_millis(60))
                .is_err()
        );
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
        fn repeated_zero_progress_times_out_and_cleans_child_and_files() {
            let fixture = Fixture::new();
            let slot = Mutex::new(None);
            let failed = AtomicBool::new(false);
            let started = Instant::now();
            let result = run(
                shell(
                    "while :; do printf 'frame=0\nout_time_us=0\nprogress=continue\n'; sleep 0.02; done",
                ),
                fixture.files(),
                permit(),
                &AtomicBool::new(false),
                &slot,
                limits(1000, Some(100)),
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
