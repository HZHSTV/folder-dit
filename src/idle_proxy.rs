//! One-at-a-time proxy preparation gated by system-wide inactivity.

use crate::proxy::{CHUNK_FRAMES, IdleChunkResult, ProxyCache, ProxySize};
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const IDLE_THRESHOLD: Duration = Duration::from_secs(60);
const ACTIVITY_POLL: Duration = Duration::from_millis(100);
const FULL_CACHE_RETRY: Duration = Duration::from_secs(5);

type IdleClock = Arc<dyn Fn() -> Option<Duration> + Send + Sync>;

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
    status: Mutex<IdleProxyStatus>,
    active: Mutex<Option<ActiveJob>>,
    wake: Condvar,
    wait_lock: Mutex<()>,
}

impl Shared {
    fn allowed(&self, clock: &IdleClock) -> bool {
        !self.stopped.load(Ordering::Acquire)
            && !self.foreground_busy.load(Ordering::Acquire)
            && clock().is_some_and(|idle| idle >= IDLE_THRESHOLD)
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
    pub fn start(paths: Vec<PathBuf>, cache: Arc<ProxyCache>, size: ProxySize) -> Self {
        Self::start_with_clock(paths, cache, size, Arc::new(crate::system_idle::idle_for))
    }

    fn start_with_clock(
        paths: Vec<PathBuf>,
        cache: Arc<ProxyCache>,
        size: ProxySize,
        clock: IdleClock,
    ) -> Self {
        let shared = Arc::new(Shared {
            stopped: AtomicBool::new(false),
            // The UI explicitly releases the worker after installing its own
            // foreground state, so an already-idle system cannot race startup.
            foreground_busy: AtomicBool::new(true),
            status: Mutex::new(IdleProxyStatus::Waiting),
            active: Mutex::new(None),
            wake: Condvar::new(),
            wait_lock: Mutex::new(()),
        });
        let worker_shared = Arc::clone(&shared);
        let thread = thread::spawn(move || run(paths, cache, size, clock, worker_shared));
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
) {
    let mut file_index = 0;
    let mut chunk_index = 0;
    let mut last_error = None;
    while file_index < paths.len() && !shared.stopped.load(Ordering::Acquire) {
        if !shared.allowed(&clock) {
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
        // Close the race between the first idle check and installing the job.
        if !shared.allowed(&clock) {
            control.cancel();
        }
        shared.set_status(IdleProxyStatus::Preparing {
            file: path.clone(),
            chunk: chunk_index,
        });
        let job_cache = Arc::clone(&cache);
        let job_control = control.clone();
        let job_path = path.clone();
        let job = thread::spawn(move || {
            job_cache.ensure_idle_chunk(
                &job_path,
                chunk_index,
                size,
                &job_control.cancelled,
                &job_control.process,
            )
        });
        while !job.is_finished() {
            if !shared.allowed(&clock) {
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
            // on the next idle period, and incomplete output is never published.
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
                    && shared.allowed(&clock)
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
    fn unsupported_idle_reading_and_startup_busy_never_touch_the_cache() {
        let fixture = Fixture::new();
        let cache = Arc::new(ProxyCache::new(fixture.0.join("cache")));
        for idle in [
            None,
            Some(Duration::from_secs(59)),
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
}
