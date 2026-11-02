//! One-at-a-time selected-video buffering and system-idle project preparation.

use crate::proxy::{CHUNK_FRAMES, IdleChunkResult, ProxyCache, ProxySize};
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const ACTIVITY_POLL: Duration = Duration::from_millis(100);
const FULL_CACHE_RETRY: Duration = Duration::from_secs(5);

type IdleClock = Arc<dyn Fn() -> Option<Duration> + Send + Sync>;

#[derive(Clone, Copy)]
enum PreparationMode {
    SystemIdle,
    Selected,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IdleProxyStatus {
    Waiting,
    Preparing { file: PathBuf, chunk: u64 },
    CacheFull,
    Complete,
    Error { file: PathBuf, message: String },
}

#[derive(Clone)]
struct ActiveJob {
    cancelled: Arc<AtomicBool>,
    process: Arc<Mutex<Option<Child>>>,
}

impl ActiveJob {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        // Never wait for a child or for the encoder's process lock on the UI.
        // The job also observes cancellation itself and always reaps its child.
        if let Ok(mut slot) = self.process.try_lock()
            && let Some(child) = slot.as_mut()
        {
            let _ = child.kill();
        }
    }
}

struct Shared {
    stopped: AtomicBool,
    foreground_busy: AtomicBool,
    idle_seconds: AtomicU64,
    status: Mutex<IdleProxyStatus>,
    active: Mutex<Option<ActiveJob>>,
    wake: Condvar,
    wait_lock: Mutex<()>,
}

impl Shared {
    fn allowed(&self, clock: &IdleClock, mode: PreparationMode) -> bool {
        !self.stopped.load(Ordering::Acquire)
            && !self.foreground_busy.load(Ordering::Acquire)
            && (matches!(mode, PreparationMode::Selected)
                || clock().is_some_and(|idle| {
                    idle >= Duration::from_secs(self.idle_seconds.load(Ordering::Acquire))
                }))
    }

    fn set_status(&self, status: IdleProxyStatus) {
        if let Ok(mut current) = self.status.lock() {
            *current = status;
        }
    }

    fn cancel_active(&self) {
        if let Ok(active) = self.active.lock()
            && let Some(active) = active.as_ref()
        {
            active.cancel();
        }
    }

    fn wait(&self, duration: Duration) {
        if let Ok(lock) = self.wait_lock.lock() {
            let _ = self.wake.wait_timeout(lock, duration);
        }
    }
}

/// Dropping or stopping this handle cancels work immediately. Cleanup and child
/// reaping remain on the scheduler thread, so GUI shutdown never joins a decoder.
/// The owned scheduler can have at most one cancellable chunk job at a time.
pub struct IdleProxyWorker {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl IdleProxyWorker {
    /// Prepare project videos after the default system-input idle delay.
    pub fn start(paths: Vec<PathBuf>, cache: Arc<ProxyCache>, size: ProxySize) -> Self {
        Self::start_with_idle_seconds(paths, cache, size, crate::preferences::DEFAULT_IDLE_SECONDS)
    }

    /// Prepare project videos after a configured system-input idle delay.
    pub fn start_with_idle_seconds(
        paths: Vec<PathBuf>,
        cache: Arc<ProxyCache>,
        size: ProxySize,
        idle_seconds: u64,
    ) -> Self {
        let worker =
            Self::start_with_clock(paths, cache, size, Arc::new(crate::system_idle::idle_for));
        worker.set_idle_seconds(idle_seconds);
        worker
    }

    /// Buffer the selected clip once from `start_chunk` to EOF, including while
    /// the user is active. Foreground encoders still have priority. Unlike idle
    /// preparation this uses normal cache eviction, and never cycles back to
    /// regenerate earlier chunks that were evicted. Initially foreground-busy.
    pub fn start_selected(
        path: PathBuf,
        start_chunk: u64,
        cache: Arc<ProxyCache>,
        size: ProxySize,
    ) -> Self {
        Self::start_mode(
            vec![path],
            cache,
            size,
            Arc::new(|| None),
            PreparationMode::Selected,
            start_chunk,
        )
    }

    fn start_with_clock(
        paths: Vec<PathBuf>,
        cache: Arc<ProxyCache>,
        size: ProxySize,
        clock: IdleClock,
    ) -> Self {
        Self::start_mode(paths, cache, size, clock, PreparationMode::SystemIdle, 0)
    }

    fn start_mode(
        paths: Vec<PathBuf>,
        cache: Arc<ProxyCache>,
        size: ProxySize,
        clock: IdleClock,
        mode: PreparationMode,
        start_chunk: u64,
    ) -> Self {
        let shared = Arc::new(Shared {
            stopped: AtomicBool::new(false),
            // The UI explicitly releases the worker after installing its own
            // foreground state, so an already-idle system cannot race startup.
            foreground_busy: AtomicBool::new(true),
            idle_seconds: AtomicU64::new(crate::preferences::DEFAULT_IDLE_SECONDS),
            status: Mutex::new(IdleProxyStatus::Waiting),
            active: Mutex::new(None),
            wake: Condvar::new(),
            wait_lock: Mutex::new(()),
        });
        let worker_shared = Arc::clone(&shared);
        let thread =
            thread::spawn(move || run(paths, cache, size, clock, worker_shared, mode, start_chunk));
        Self {
            shared,
            thread: Some(thread),
        }
    }

    pub fn set_foreground_busy(&self, busy: bool) {
        let previous = self.shared.foreground_busy.swap(busy, Ordering::AcqRel);
        if busy {
            self.shared.cancel_active();
        }
        if previous != busy {
            self.shared.wake.notify_all();
        }
    }

    /// Wake eligibility checks after a saved delay change without losing the
    /// current file/chunk cursor. An active job cancels if the new threshold
    /// exceeds the observed idle time; selected-video buffering ignores it.
    pub fn set_idle_seconds(&self, seconds: u64) {
        if self.shared.idle_seconds.swap(seconds, Ordering::AcqRel) != seconds {
            self.shared.wake.notify_all();
        }
    }

    pub fn stop(&self) {
        self.shared.stopped.store(true, Ordering::Release);
        self.shared.cancel_active();
        self.shared.wake.notify_all();
    }

    pub fn status(&self) -> IdleProxyStatus {
        self.shared
            .status
            .lock()
            .map(|status| status.clone())
            .unwrap_or(IdleProxyStatus::Waiting)
    }
}

impl Drop for IdleProxyWorker {
    fn drop(&mut self) {
        self.stop();
        // The scheduler owns the job handle, joins it after cancellation, and
        // exits. Dropping its handle does not leave an uncancellable encode.
        self.thread.take();
    }
}

fn run(
    paths: Vec<PathBuf>,
    cache: Arc<ProxyCache>,
    size: ProxySize,
    clock: IdleClock,
    shared: Arc<Shared>,
    mode: PreparationMode,
    start_chunk: u64,
) {
    let mut file_index = 0;
    let mut chunk_index = start_chunk;
    let mut last_error = None;
    while file_index < paths.len() && !shared.stopped.load(Ordering::Acquire) {
        if !shared.allowed(&clock, mode) {
            shared.set_status(IdleProxyStatus::Waiting);
            shared.wait(ACTIVITY_POLL);
            continue;
        }
        let path = paths[file_index].clone();
        let control = ActiveJob {
            cancelled: Arc::new(AtomicBool::new(false)),
            process: Arc::new(Mutex::new(None)),
        };
        if let Ok(mut active) = shared.active.lock() {
            *active = Some(control.clone());
        } else {
            break;
        }
        // Close the race between the first eligibility check and installing the job.
        if !shared.allowed(&clock, mode) {
            control.cancel();
        }
        shared.set_status(IdleProxyStatus::Preparing {
            file: path.clone(),
            chunk: chunk_index,
        });
        let job_cache = Arc::clone(&cache);
        let job_control = control.clone();
        let job_path = path.clone();
        let job = thread::spawn(move || match mode {
            PreparationMode::SystemIdle => job_cache.ensure_idle_chunk(
                &job_path,
                chunk_index,
                size,
                &job_control.cancelled,
                &job_control.process,
            ),
            PreparationMode::Selected => job_cache
                .ensure_chunk(
                    &job_path,
                    chunk_index,
                    size,
                    &job_control.cancelled,
                    &job_control.process,
                )
                .map(IdleChunkResult::Ready),
        });
        while !job.is_finished() {
            if !shared.allowed(&clock, mode) {
                control.cancel();
            }
            shared.wait(ACTIVITY_POLL);
        }
        let result = job
            .join()
            .unwrap_or_else(|_| Err("后台代理任务意外退出".into()));
        if let Ok(mut active) = shared.active.lock() {
            active.take();
        }
        if shared.stopped.load(Ordering::Acquire) {
            break;
        }
        if control.cancelled.load(Ordering::Acquire) {
            // Activity preserves the exact cursor. A completed chunk is reused
            // when work resumes, and incomplete output is never published.
            continue;
        }
        match result {
            Ok(IdleChunkResult::Ready(Some(chunk))) if chunk.frame_count == CHUNK_FRAMES => {
                chunk_index += 1;
            }
            Ok(IdleChunkResult::Ready(_)) => {
                file_index += 1;
                chunk_index = 0;
            }
            Ok(IdleChunkResult::CacheFull) => {
                shared.set_status(IdleProxyStatus::CacheFull);
                let revision = cache.revision();
                let retry_at = Instant::now() + FULL_CACHE_RETRY;
                while !shared.stopped.load(Ordering::Acquire)
                    && shared.allowed(&clock, mode)
                    && cache.revision() == revision
                    && Instant::now() < retry_at
                {
                    shared.wait(ACTIVITY_POLL);
                }
            }
            Err(message) => {
                let error = IdleProxyStatus::Error {
                    file: path,
                    message,
                };
                shared.set_status(error.clone());
                last_error = Some(error);
                file_index += 1;
                chunk_index = 0;
                // Leave a readable status before advancing to the next file.
                shared.wait(Duration::from_secs(1));
            }
        }
    }
    if !shared.stopped.load(Ordering::Acquire) {
        shared.set_status(last_error.unwrap_or(IdleProxyStatus::Complete));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;
    use std::sync::atomic::AtomicU64;
    use std::time::SystemTime;

    static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "folder-idle-proxy-{}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed),
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn source(&self) -> Option<PathBuf> {
            let ffmpeg = std::env::var_os("FOLDER_FFMPEG").unwrap_or_else(|| "ffmpeg".into());
            if Command::new(&ffmpeg).arg("-version").output().is_err() {
                eprintln!("FFmpeg unavailable; skipping idle integration test");
                return None;
            }
            let source = self.0.join("source.mp4");
            let output = Command::new(ffmpeg)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-nostdin",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=640x360:rate=24:duration=2.5",
                    "-c:v",
                    "mpeg4",
                    "-q:v",
                    "2",
                    "-threads",
                    "2",
                ])
                .arg(&source)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            Some(source)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn wait_until(mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !condition() {
            assert!(
                Instant::now() < deadline,
                "idle worker did not reach expected state"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }
    fn stop_and_join(mut worker: IdleProxyWorker) {
        worker.stop();
        worker.thread.take().unwrap().join().unwrap();
        assert!(worker.shared.active.lock().unwrap().is_none());
    }

    #[test]
    fn constructors_preserve_default_api_and_configurable_delay() {
        let fixture = Fixture::new();
        let cache = Arc::new(ProxyCache::new(fixture.0.join("cache")));
        let size = ProxySize {
            width: 160,
            height: 90,
        };
        for (worker, seconds) in [
            (
                IdleProxyWorker::start(Vec::new(), Arc::clone(&cache), size),
                15,
            ),
            (
                IdleProxyWorker::start_with_idle_seconds(Vec::new(), Arc::clone(&cache), size, 45),
                45,
            ),
        ] {
            let at_threshold: IdleClock = Arc::new(move || Some(Duration::from_secs(seconds)));
            let before_threshold: IdleClock =
                Arc::new(move || Some(Duration::from_millis(seconds * 1000 - 1)));
            // Both public constructors must retain the startup foreground guard.
            assert!(
                !worker
                    .shared
                    .allowed(&at_threshold, PreparationMode::SystemIdle)
            );
            worker.set_foreground_busy(false);
            assert!(
                !worker
                    .shared
                    .allowed(&before_threshold, PreparationMode::SystemIdle)
            );
            assert!(
                worker
                    .shared
                    .allowed(&at_threshold, PreparationMode::SystemIdle)
            );
            stop_and_join(worker);
        }
        assert!(!fixture.0.join("cache").exists());
    }

    #[test]
    fn idle_delay_checks_exact_boundaries_and_never_delays_selected_buffering() {
        let fixture = Fixture::new();
        let worker = IdleProxyWorker::start_with_clock(
            Vec::new(),
            Arc::new(ProxyCache::new(fixture.0.join("cache"))),
            ProxySize {
                width: 160,
                height: 90,
            },
            Arc::new(|| None),
        );
        worker.set_foreground_busy(false);
        for (idle, expected) in [
            (None, false),
            (Some(Duration::from_millis(14_999)), false),
            (Some(Duration::from_secs(15)), true),
        ] {
            let clock: IdleClock = Arc::new(move || idle);
            assert_eq!(
                worker.shared.allowed(&clock, PreparationMode::SystemIdle),
                expected
            );
        }
        let clock: IdleClock = Arc::new(|| Some(Duration::from_secs(15)));
        worker.set_idle_seconds(16);
        assert!(!worker.shared.allowed(&clock, PreparationMode::SystemIdle));
        worker.set_idle_seconds(5);
        assert!(worker.shared.allowed(&clock, PreparationMode::SystemIdle));
        worker.set_idle_seconds(3600);
        let unsupported: IdleClock = Arc::new(|| None);
        assert!(
            worker
                .shared
                .allowed(&unsupported, PreparationMode::Selected)
        );
        worker.set_foreground_busy(true);
        assert!(
            !worker
                .shared
                .allowed(&unsupported, PreparationMode::Selected)
        );
        assert!(!fixture.0.join("cache").exists());
        stop_and_join(worker);
    }

    #[test]
    fn raising_idle_delay_cancels_encoding_and_lowering_resumes_the_same_source() {
        let fixture = Fixture::new();
        let Some(source) = fixture.source() else {
            return;
        };
        let cache = Arc::new(ProxyCache::new(fixture.0.join("cache")));
        let size = ProxySize {
            width: 3840,
            height: 2160,
        };
        let worker = IdleProxyWorker::start_with_clock(
            vec![source.clone()],
            Arc::clone(&cache),
            size,
            Arc::new(|| Some(Duration::from_secs(15))),
        );
        worker.set_foreground_busy(false);
        let mut active = None;
        wait_until(|| {
            active = worker.shared.active.lock().unwrap().clone();
            active
                .as_ref()
                .is_some_and(|job| job.process.lock().unwrap().is_some())
        });
        let active = active.unwrap();
        worker.set_idle_seconds(16);
        let changed_at = Instant::now();
        wait_until(|| active.cancelled.load(Ordering::Acquire));
        assert!(changed_at.elapsed() < Duration::from_secs(2));
        wait_until(|| worker.status() == IdleProxyStatus::Waiting);
        assert!(active.process.lock().unwrap().is_none());
        worker.set_idle_seconds(15);
        wait_until(|| worker.status() == IdleProxyStatus::Complete);
        assert_eq!(
            cache.completed_ranges(&source, size).unwrap(),
            vec![(0.0, 2.5)]
        );
        stop_and_join(worker);
    }

    #[test]
    fn unsupported_idle_reading_and_startup_busy_never_touch_the_cache() {
        let fixture = Fixture::new();
        let cache = Arc::new(ProxyCache::new(fixture.0.join("cache")));
        for idle in [
            None,
            Some(Duration::from_secs(14)),
            Some(Duration::from_secs(61)),
        ] {
            let worker = IdleProxyWorker::start_with_clock(
                vec![fixture.0.join("not-opened.mov")],
                Arc::clone(&cache),
                ProxySize {
                    width: 160,
                    height: 90,
                },
                Arc::new(move || idle),
            );
            if idle != Some(Duration::from_secs(61)) {
                worker.set_foreground_busy(false);
            }
            thread::sleep(Duration::from_millis(130));
            assert_eq!(worker.status(), IdleProxyStatus::Waiting);
            assert!(!fixture.0.join("cache").exists());
            stop_and_join(worker);
        }
    }

    #[test]
    fn system_activity_cancels_and_idle_resume_completes_the_same_file() {
        let fixture = Fixture::new();
        let Some(source) = fixture.source() else {
            return;
        };
        let cache = Arc::new(ProxyCache::new(fixture.0.join("cache")));
        let idle = Arc::new(AtomicU64::new(61));
        let idle_read = Arc::clone(&idle);
        let size = ProxySize {
            width: 3840,
            height: 2160,
        };
        let worker = IdleProxyWorker::start_with_clock(
            vec![source.clone()],
            Arc::clone(&cache),
            size,
            Arc::new(move || Some(Duration::from_secs(idle_read.load(Ordering::Acquire)))),
        );
        worker.set_foreground_busy(false);
        let mut active = None;
        wait_until(|| {
            active = worker.shared.active.lock().unwrap().clone();
            active
                .as_ref()
                .is_some_and(|job| job.process.lock().unwrap().is_some())
        });
        let active = active.unwrap();
        idle.store(0, Ordering::Release);
        let cancelled_at = Instant::now();
        wait_until(|| active.cancelled.load(Ordering::Acquire));
        assert!(cancelled_at.elapsed() < Duration::from_secs(2));
        wait_until(|| worker.status() == IdleProxyStatus::Waiting);
        assert!(
            active.process.lock().unwrap().is_none(),
            "cancelled child was reaped"
        );
        // A foreground task prevents resumption even once the system is idle.
        worker.set_foreground_busy(true);
        idle.store(61, Ordering::Release);
        thread::sleep(Duration::from_millis(150));
        assert_eq!(worker.status(), IdleProxyStatus::Waiting);
        worker.set_foreground_busy(false);
        wait_until(|| worker.status() == IdleProxyStatus::Complete);
        assert_eq!(
            cache.completed_ranges(&source, size).unwrap(),
            vec![(0.0, 2.5)]
        );
        stop_and_join(worker);
    }

    #[test]
    fn stop_is_nonjoining_and_reaps_an_active_encoder() {
        let fixture = Fixture::new();
        let Some(source) = fixture.source() else {
            return;
        };
        let cache = Arc::new(ProxyCache::new(fixture.0.join("cache")));
        let worker = IdleProxyWorker::start_with_clock(
            vec![source],
            cache,
            ProxySize {
                width: 3840,
                height: 2160,
            },
            Arc::new(|| Some(Duration::from_secs(61))),
        );
        worker.set_foreground_busy(false);
        let mut active = None;
        wait_until(|| {
            active = worker.shared.active.lock().unwrap().clone();
            active
                .as_ref()
                .is_some_and(|job| job.process.lock().unwrap().is_some())
        });
        let start = Instant::now();
        worker.stop();
        assert!(start.elapsed() < Duration::from_secs(1));
        stop_and_join(worker);
        assert!(active.unwrap().process.lock().unwrap().is_none());
    }

    #[test]
    fn full_cache_waits_without_eviction_or_a_busy_loop() {
        let fixture = Fixture::new();
        let Some(source) = fixture.source() else {
            return;
        };
        let root = fixture.0.join("cache");
        let directory = root.join("source-0123456789abcdef");
        fs::create_dir_all(&directory).unwrap();
        let filler = directory.join("chunk-00000000000000000000.ts");
        fs::File::create(&filler)
            .unwrap()
            .set_len(512 * 1024 * 1024)
            .unwrap();
        let cache = Arc::new(ProxyCache::new(root));
        let calls = Arc::new(AtomicU64::new(0));
        let clock_calls = Arc::clone(&calls);
        let worker = IdleProxyWorker::start_with_clock(
            vec![source],
            Arc::clone(&cache),
            ProxySize {
                width: 160,
                height: 90,
            },
            Arc::new(move || {
                clock_calls.fetch_add(1, Ordering::Relaxed);
                Some(Duration::from_secs(61))
            }),
        );
        worker.set_foreground_busy(false);
        wait_until(|| worker.status() == IdleProxyStatus::CacheFull);
        let previous = calls.load(Ordering::Relaxed);
        thread::sleep(Duration::from_millis(350));
        assert_eq!(worker.status(), IdleProxyStatus::CacheFull);
        assert!(
            calls.load(Ordering::Relaxed) - previous < 10,
            "full cache must sleep rather than spin"
        );
        assert!(worker.shared.active.lock().unwrap().is_none());
        assert_eq!(cache.revision(), 0);
        assert_eq!(fs::metadata(&filler).unwrap().len(), 512 * 1024 * 1024);
        stop_and_join(worker);
    }

    #[test]
    fn a_failed_source_is_reported_and_does_not_block_later_videos() {
        let fixture = Fixture::new();
        let Some(source) = fixture.source() else {
            return;
        };
        let missing = fixture.0.join("missing.mov");
        let cache = Arc::new(ProxyCache::new(fixture.0.join("cache")));
        let size = ProxySize {
            width: 160,
            height: 90,
        };
        let worker = IdleProxyWorker::start_with_clock(
            vec![missing.clone(), source.clone()],
            Arc::clone(&cache),
            size,
            Arc::new(|| Some(Duration::from_secs(61))),
        );
        worker.set_foreground_busy(false);
        wait_until(|| worker.thread.as_ref().unwrap().is_finished());
        assert!(matches!(worker.status(), IdleProxyStatus::Error { file, .. } if file == missing));
        assert_eq!(
            cache.completed_ranges(&source, size).unwrap(),
            vec![(0.0, 2.5)]
        );
        stop_and_join(worker);
    }

    #[test]
    fn selected_clip_ignores_system_activity_and_starts_at_the_requested_chunk() {
        let fixture = Fixture::new();
        let Some(source) = fixture.source() else {
            return;
        };
        let cache = Arc::new(ProxyCache::new(fixture.0.join("cache")));
        let size = ProxySize {
            width: 160,
            height: 90,
        };
        let clock_calls = Arc::new(AtomicU64::new(0));
        let calls = Arc::clone(&clock_calls);
        let worker = IdleProxyWorker::start_mode(
            vec![source.clone()],
            Arc::clone(&cache),
            size,
            Arc::new(move || {
                calls.fetch_add(1, Ordering::Relaxed);
                Some(Duration::ZERO)
            }),
            PreparationMode::Selected,
            1,
        );
        thread::sleep(Duration::from_millis(130));
        assert_eq!(worker.status(), IdleProxyStatus::Waiting);
        assert!(!fixture.0.join("cache").exists());
        worker.set_foreground_busy(false);
        wait_until(|| worker.status() == IdleProxyStatus::Complete);
        assert_eq!(clock_calls.load(Ordering::Relaxed), 0);
        assert_eq!(
            cache.completed_ranges(&source, size).unwrap(),
            vec![(2.0, 2.5)]
        );
        let revision = cache.revision();
        thread::sleep(Duration::from_millis(150));
        assert_eq!(cache.revision(), revision, "completed work must not cycle");
        stop_and_join(worker);
    }

    #[test]
    fn selected_clip_yields_to_foreground_work_and_resumes_its_cursor() {
        let fixture = Fixture::new();
        let Some(source) = fixture.source() else {
            return;
        };
        let cache = Arc::new(ProxyCache::new(fixture.0.join("cache")));
        let size = ProxySize {
            width: 3840,
            height: 2160,
        };
        let worker = IdleProxyWorker::start_selected(source.clone(), 1, Arc::clone(&cache), size);
        worker.set_foreground_busy(false);
        let mut active = None;
        wait_until(|| {
            active = worker.shared.active.lock().unwrap().clone();
            active
                .as_ref()
                .is_some_and(|job| job.process.lock().unwrap().is_some())
        });
        let active = active.unwrap();
        worker.set_foreground_busy(true);
        assert!(active.cancelled.load(Ordering::Acquire));
        wait_until(|| worker.status() == IdleProxyStatus::Waiting);
        assert!(
            active.process.lock().unwrap().is_none(),
            "cancelled child was reaped"
        );
        let revision = cache.revision();
        thread::sleep(Duration::from_millis(150));
        assert_eq!(worker.status(), IdleProxyStatus::Waiting);
        assert_eq!(cache.revision(), revision);
        worker.set_foreground_busy(false);
        wait_until(|| worker.status() == IdleProxyStatus::Complete);
        assert_eq!(
            cache.completed_ranges(&source, size).unwrap(),
            vec![(2.0, 2.5)]
        );
        stop_and_join(worker);
    }

    #[test]
    fn dropping_selected_clip_cancels_and_reaps_without_joining_the_ui() {
        let fixture = Fixture::new();
        let Some(source) = fixture.source() else {
            return;
        };
        let worker = IdleProxyWorker::start_selected(
            source,
            0,
            Arc::new(ProxyCache::new(fixture.0.join("cache"))),
            ProxySize {
                width: 3840,
                height: 2160,
            },
        );
        worker.set_foreground_busy(false);
        let mut active = None;
        wait_until(|| {
            active = worker.shared.active.lock().unwrap().clone();
            active
                .as_ref()
                .is_some_and(|job| job.process.lock().unwrap().is_some())
        });
        let active = active.unwrap();
        let shared = Arc::clone(&worker.shared);
        let start = Instant::now();
        drop(worker);
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(active.cancelled.load(Ordering::Acquire));
        wait_until(|| shared.active.lock().unwrap().is_none());
        assert!(
            active.process.lock().unwrap().is_none(),
            "dropped worker reaped its child"
        );
    }

    #[test]
    fn selected_clip_can_evict_old_cache_instead_of_waiting_at_the_idle_budget() {
        let fixture = Fixture::new();
        let Some(source) = fixture.source() else {
            return;
        };
        let root = fixture.0.join("cache");
        let directory = root.join("source-0123456789abcdef");
        fs::create_dir_all(&directory).unwrap();
        let filler = directory.join("chunk-00000000000000000000.ts");
        let file = fs::File::create(&filler).unwrap();
        file.set_len(512 * 1024 * 1024).unwrap();
        file.set_times(
            fs::FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(120)),
        )
        .unwrap();
        drop(file);
        let cache = Arc::new(ProxyCache::new(root));
        let size = ProxySize {
            width: 160,
            height: 90,
        };
        let worker = IdleProxyWorker::start_selected(source.clone(), 0, Arc::clone(&cache), size);
        worker.set_foreground_busy(false);
        wait_until(|| worker.status() == IdleProxyStatus::Complete);
        assert!(
            !filler.exists(),
            "selected buffering may evict old unleased chunks"
        );
        assert_eq!(
            cache.completed_ranges(&source, size).unwrap(),
            vec![(0.0, 2.5)]
        );
        stop_and_join(worker);
    }
}
