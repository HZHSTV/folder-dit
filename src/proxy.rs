//! Small, reusable video proxies generated only when a playback position needs them.

use std::collections::HashMap;
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::thread;
use std::time::{Duration, SystemTime};

pub const CHUNK_SECONDS: f64 = 2.0;
pub const PROXY_FPS: f64 = 24.0;
pub const CHUNK_FRAMES: u64 = (CHUNK_SECONDS * PROXY_FPS) as u64;
const PROXY_CRF: u8 = 32;
const PROXY_MAX_RATE_KBPS: u32 = 1000;
const PROXY_BUFFER_KBITS: u32 = 2000;
const FORMAT_VERSION: &str = "folder-dit-proxy-v3";
const CACHE_LIMIT: u64 = 512 * 1024 * 1024;
const EVICTION_AGE: Duration = Duration::from_secs(60);
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
type LockMap = HashMap<PathBuf, Weak<Mutex<()>>>;
static CHUNK_LOCKS: OnceLock<Mutex<LockMap>> = OnceLock::new();
static LEASES: OnceLock<Mutex<HashMap<PathBuf, Weak<()>>>> = OnceLock::new();

fn encoding_signature() -> String {
    format!(
        "{FORMAT_VERSION}-h264-crf{PROXY_CRF}-{PROXY_FPS}fps-{CHUNK_SECONDS}s-maxrate{PROXY_MAX_RATE_KBPS}k-bufsize{PROXY_BUFFER_KBITS}k"
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProxySize {
    pub width: usize,
    pub height: usize,
}

impl ProxySize {
    pub fn for_preview_width(width: f32) -> Self {
        if width >= 1100.0 {
            Self {
                width: 1280,
                height: 720,
            }
        } else if width >= 700.0 {
            Self {
                width: 854,
                height: 480,
            }
        } else {
            Self {
                width: 640,
                height: 360,
            }
        }
    }
}

/// Keep this value alive while decoding its path so cache cleanup cannot evict it.
#[derive(Clone, Debug)]
pub struct ProxyChunk {
    pub path: PathBuf,
    pub start_seconds: f64,
    pub frame_count: u64,
    _lease: Arc<()>,
}

#[derive(Clone, Debug)]
pub struct ProxyCache {
    root: PathBuf,
}

impl Default for ProxyCache {
    fn default() -> Self {
        let root = std::env::var_os("FOLDER_PROXY_CACHE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("folder-dit-proxies-v1"));
        Self::new(root)
    }
}

#[derive(Debug, PartialEq, Eq, Hash)]
struct SourceIdentity {
    path: PathBuf,
    length: u64,
    modified: SystemTime,
    size: ProxySize,
}

impl SourceIdentity {
    fn read(source: &Path, size: ProxySize) -> Result<Self, String> {
        let path = source
            .canonicalize()
            .map_err(|error| format!("无法定位代理源文件：{error}"))?;
        let metadata = fs::metadata(&path).map_err(|error| error.to_string())?;
        if !metadata.is_file() {
            return Err("代理源不是普通文件".into());
        }
        Ok(Self {
            path,
            length: metadata.len(),
            modified: metadata
                .modified()
                .map_err(|error| format!("无法读取源文件修改时间：{error}"))?,
            size,
        })
    }

    fn key(&self) -> String {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        encoding_signature().hash(&mut hasher);
        self.hash(&mut hasher);
        format!("source-{:016x}", hasher.finish())
    }

    fn marker(&self) -> String {
        // Debug formatting escapes embedded newlines in paths, and the complete
        // identity is checked in addition to the directory's compact hash.
        format!("{}\n{self:?}\n", encoding_signature())
    }
}

impl ProxyCache {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// Return a completed chunk, or `None` when the requested interval is past EOF.
    /// `process` is the encoding child slot, separate from the playback decoder.
    pub fn ensure_chunk(
        &self,
        source: &Path,
        index: u64,
        size: ProxySize,
        cancelled: &AtomicBool,
        process: &Mutex<Option<Child>>,
    ) -> Result<Option<ProxyChunk>, String> {
        check_cancelled(cancelled)?;
        if size.width == 0
            || size.height == 0
            || size.width % 2 != 0
            || size.height % 2 != 0
            || size.width > 8192
            || size.height > 8192
        {
            return Err("代理尺寸必须是正偶数且不超过 8192".into());
        }
        let identity = SourceIdentity::read(source, size)?;
        fs::create_dir_all(&self.root).map_err(|error| format!("无法创建代理缓存：{error}"))?;
        let root = self
            .root
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let directory = root.join(identity.key());
        let path = directory.join(format!("chunk-{index:020}.ts"));
        let marker_path = path.with_extension("meta");
        let lock = chunk_lock(&path)?;
        let _guard = loop {
            check_cancelled(cancelled)?;
            match lock.try_lock() {
                Ok(guard) => break guard,
                Err(std::sync::TryLockError::WouldBlock) => {
                    thread::sleep(Duration::from_millis(20));
                }
                Err(_) => return Err("代理缓存锁已失效".into()),
            }
        };
        if SourceIdentity::read(source, size)? != identity {
            return Err("源文件在等待代理期间发生变化，请重试".into());
        }
        let lease = lease_for(&path)?;
        let marker = identity.marker();
        if let Some(frames) = read_marker(&marker_path, &marker) {
            if frames == 0 {
                return Ok(None);
            }
            if fs::metadata(&path).is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0) {
                return Ok(Some(ProxyChunk {
                    path,
                    start_seconds: index as f64 * CHUNK_SECONDS,
                    frame_count: frames,
                    _lease: lease,
                }));
            }
        }
        // A completed short chunk establishes EOF without another FFmpeg process.
        if index > 0 {
            let previous = directory.join(format!("chunk-{:020}.meta", index - 1));
            if read_marker(&previous, &marker).is_some_and(|frames| frames < CHUNK_FRAMES) {
                return Ok(None);
            }
        }
        fs::create_dir_all(&directory).map_err(|error| format!("无法创建代理缓存：{error}"))?;
        let temporary = TemporaryOutput::new(&path);
        let frames = encode_chunk(
            &identity.path,
            &temporary.path,
            index,
            size,
            cancelled,
            process,
        )?;
        check_cancelled(cancelled)?;
        if SourceIdentity::read(source, size)? != identity {
            return Err("源文件在代理生成期间发生变化，请重试".into());
        }
        let mut publication = PendingPublication {
            path: path.clone(),
            marker: marker_path.clone(),
            armed: false,
        };
        if frames > 0 {
            if !fs::metadata(&temporary.path)
                .is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
            {
                return Err("FFmpeg 未生成有效的代理文件".into());
            }
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&temporary.path)
                .and_then(|file| file.sync_all())
                .map_err(|error| format!("无法同步代理文件：{error}"))?;
            fs::rename(&temporary.path, &path)
                .map_err(|error| format!("无法发布代理文件：{error}"))?;
            publication.armed = true;
        }
        // Readers require this marker; an interrupted encode is never a cache hit.
        let marker_temporary = TemporaryOutput::new(&marker_path);
        let mut file = File::create(&marker_temporary.path).map_err(|error| error.to_string())?;
        write!(file, "{marker}{frames}\n").map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        check_cancelled(cancelled)?;
        fs::rename(&marker_temporary.path, &marker_path).map_err(|error| error.to_string())?;
        publication.armed = false;
        self.cleanup();
        if frames == 0 {
            Ok(None)
        } else {
            Ok(Some(ProxyChunk {
                path,
                start_seconds: index as f64 * CHUNK_SECONDS,
                frame_count: frames,
                _lease: lease,
            }))
        }
    }

    fn cleanup(&self) {
        let Ok(root) = self.root.canonicalize() else {
            return;
        };
        let Ok(directories) = fs::read_dir(root) else {
            return;
        };
        let mut candidates = Vec::new();
        let mut total = 0_u64;
        for directory in directories.flatten() {
            let name = directory.file_name().to_string_lossy().into_owned();
            if name.len() != 23
                || !name.starts_with("source-")
                || !name[7..].bytes().all(|byte| byte.is_ascii_hexdigit())
                || !directory.file_type().is_ok_and(|kind| kind.is_dir())
            {
                continue;
            }
            let Ok(files) = fs::read_dir(directory.path()) else {
                continue;
            };
            for entry in files.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.len() != 29
                    || !name.starts_with("chunk-")
                    || !name.ends_with(".ts")
                    || !name[6..26].bytes().all(|byte| byte.is_ascii_digit())
                    || !entry.file_type().is_ok_and(|kind| kind.is_file())
                {
                    continue;
                }
                if let Ok(metadata) = entry.metadata() {
                    total = total.saturating_add(metadata.len());
                    if let Ok(modified) = metadata.modified() {
                        candidates.push((modified, metadata.len(), entry.path()));
                    }
                }
            }
        }
        if total <= CACHE_LIMIT {
            return;
        }
        candidates.sort_by_key(|(modified, _, _)| *modified);
        for (modified, length, path) in candidates {
            if total <= CACHE_LIMIT {
                break;
            }
            if modified.elapsed().unwrap_or_default() < EVICTION_AGE {
                continue;
            }
            // Serialize lease acquisition and removal to close the read/evict race.
            let Ok(mut leases) = LEASES.get_or_init(Default::default).lock() else {
                return;
            };
            if leases.get(&path).and_then(Weak::upgrade).is_some() {
                continue;
            }
            if fs::remove_file(&path).is_ok() {
                let _ = fs::remove_file(path.with_extension("meta"));
                leases.remove(&path);
                total = total.saturating_sub(length);
            }
        }
    }
}

fn read_marker(path: &Path, expected: &str) -> Option<u64> {
    let data = fs::read_to_string(path).ok()?;
    let frames = data.strip_prefix(expected)?.trim().parse::<u64>().ok()?;
    (frames <= CHUNK_FRAMES).then_some(frames)
}

fn chunk_lock(path: &Path) -> Result<Arc<Mutex<()>>, String> {
    let mut locks = CHUNK_LOCKS
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| "代理缓存锁已失效")?;
    locks.retain(|_, value| value.strong_count() > 0);
    if let Some(lock) = locks.get(path).and_then(Weak::upgrade) {
        return Ok(lock);
    }
    let lock = Arc::new(Mutex::new(()));
    locks.insert(path.to_path_buf(), Arc::downgrade(&lock));
    Ok(lock)
}

fn lease_for(path: &Path) -> Result<Arc<()>, String> {
    let mut leases = LEASES
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| "代理缓存租约已失效")?;
    leases.retain(|_, value| value.strong_count() > 0);
    if let Some(lease) = leases.get(path).and_then(Weak::upgrade) {
        return Ok(lease);
    }
    let lease = Arc::new(());
    leases.insert(path.to_path_buf(), Arc::downgrade(&lease));
    Ok(lease)
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Relaxed) {
        Err("代理生成已取消".into())
    } else {
        Ok(())
    }
}

struct TemporaryOutput {
    path: PathBuf,
}

struct PendingPublication {
    path: PathBuf,
    marker: PathBuf,
    armed: bool,
}

impl Drop for PendingPublication {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.marker);
            let _ = fs::remove_file(&self.path);
        }
    }
}

impl TemporaryOutput {
    fn new(destination: &Path) -> Self {
        let suffix = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        Self {
            path: destination.with_extension(format!("partial-{}-{suffix}", std::process::id())),
        }
    }
}

impl Drop for TemporaryOutput {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn encode_chunk(
    source: &Path,
    destination: &Path,
    index: u64,
    size: ProxySize,
    cancelled: &AtomicBool,
    process: &Mutex<Option<Child>>,
) -> Result<u64, String> {
    let executable = std::env::var_os("FOLDER_FFMPEG").unwrap_or_else(|| "ffmpeg".into());
    let filter = format!(
        "fps={PROXY_FPS},scale={}:{}:force_original_aspect_ratio=decrease,pad={}:{}:(ow-iw)/2:(oh-ih)/2,setsar=1,setpts=PTS-STARTPTS",
        size.width, size.height, size.width, size.height
    );
    // Holding the slot lock while checking cancellation and installing the child
    // ensures a concurrent stop cannot miss a newly spawned encoder.
    let mut slot = process.lock().map_err(|_| "代理进程锁已失效")?;
    check_cancelled(cancelled)?;
    if slot.is_some() {
        return Err("代理编码进程仍在运行".into());
    }
    let mut child = Command::new(executable)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-y",
            "-ss",
        ])
        .arg(format!("{:.6}", index as f64 * CHUNK_SECONDS))
        .args(["-threads", "2", "-i"])
        .arg(source)
        .arg("-t")
        .arg(CHUNK_SECONDS.to_string())
        .args(["-map", "0:v:0", "-an", "-sn", "-dn", "-vf"])
        .arg(filter)
        .arg("-frames:v")
        .arg(CHUNK_FRAMES.to_string())
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-crf"])
        .arg(PROXY_CRF.to_string())
        .arg("-maxrate")
        .arg(format!("{PROXY_MAX_RATE_KBPS}k"))
        .arg("-bufsize")
        .arg(format!("{PROXY_BUFFER_KBITS}k"))
        .args(["-threads", "2", "-pix_fmt", "yuv420p", "-g"])
        .arg(PROXY_FPS.to_string())
        .args([
            "-bf",
            "0",
            "-muxdelay",
            "0",
            "-muxpreload",
            "0",
            "-progress",
            "pipe:1",
            "-nostats",
            "-f",
            "mpegts",
        ])
        .arg(destination)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("无法启动代理编码：{error}"))?;
    let stdout = child.stdout.take().expect("piped FFmpeg stdout");
    let stderr = child.stderr.take().expect("piped FFmpeg stderr");
    let child_id = child.id();
    *slot = Some(child);
    drop(slot);
    let progress = thread::spawn(move || {
        let mut frames = 0;
        let mut complete = false;
        for line in BufReader::new(stdout).lines() {
            let line = line.map_err(|error| format!("无法读取代理编码进度：{error}"))?;
            if let Some(value) = line.strip_prefix("frame=") {
                if let Ok(value) = value.trim().parse::<u64>() {
                    frames = value;
                }
            }
            complete |= line == "progress=end";
        }
        if complete {
            Ok(frames)
        } else {
            Err("代理编码进度没有完成标记".to_string())
        }
    });
    let errors = thread::spawn(move || {
        let mut reader = BufReader::new(stderr);
        let mut captured = Vec::new();
        let mut buffer = [0_u8; 4096];
        while let Ok(count) = reader.read(&mut buffer) {
            if count == 0 {
                break;
            }
            let keep = count.min(16_384_usize.saturating_sub(captured.len()));
            captured.extend_from_slice(&buffer[..keep]);
        }
        String::from_utf8_lossy(&captured).trim().to_string()
    });
    let status = loop {
        let mut slot = process.lock().map_err(|_| "代理进程锁已失效")?;
        let Some(child) = slot.as_mut().filter(|child| child.id() == child_id) else {
            break Err("代理编码进程已被移除".to_string());
        };
        if cancelled.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            slot.take();
            break Err("代理生成已取消".to_string());
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                slot.take();
                break Ok(status);
            }
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                slot.take();
                break Err(format!("无法等待代理编码：{error}"));
            }
        }
        drop(slot);
        thread::sleep(Duration::from_millis(20));
    };
    let frames = progress.join().map_err(|_| "代理编码进度读取失败")?;
    let errors = errors.join().map_err(|_| "代理编码错误读取失败")?;
    let status = status?;
    check_cancelled(cancelled)?;
    if !status.success() {
        return Err(format!("代理编码失败（{status}）：{errors}"));
    }
    let frames = frames?;
    if frames > CHUNK_FRAMES {
        return Err("代理片段超过预定长度".into());
    }
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Option<Self> {
            if Command::new(ffmpeg()).arg("-version").output().is_err() {
                eprintln!("FFmpeg unavailable; skipping proxy integration test");
                return None;
            }
            let path = std::env::temp_dir().join(format!(
                "folder-proxy-test-{}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            let fixture = Self(path);
            fixture.make_source("red");
            Some(fixture)
        }

        fn source(&self) -> PathBuf {
            self.0.join("source.mp4")
        }

        fn cache(&self) -> ProxyCache {
            ProxyCache::new(self.0.join("cache"))
        }

        fn make_source(&self, color: &str) {
            let output = Command::new(ffmpeg())
                .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
                .arg(format!("color=c={color}:s=160x90:r=24:d=9.5"))
                .args([
                    "-vf", "drawbox=c=blue:t=fill:enable='gte(t,4)',drawbox=c=green:t=fill:enable='gte(t,8)'",
                    "-c:v", "libx264", "-preset", "ultrafast", "-crf", "0", "-threads", "2", "-pix_fmt", "yuv420p",
                ])
                .arg(self.source())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn ffmpeg() -> std::ffi::OsString {
        std::env::var_os("FOLDER_FFMPEG").unwrap_or_else(|| "ffmpeg".into())
    }

    fn size() -> ProxySize {
        ProxySize {
            width: 160,
            height: 90,
        }
    }

    fn chunk(fixture: &Fixture, index: u64) -> Option<ProxyChunk> {
        fixture
            .cache()
            .ensure_chunk(
                &fixture.source(),
                index,
                size(),
                &AtomicBool::new(false),
                &Mutex::new(None),
            )
            .unwrap()
    }

    fn first_pixel(path: &Path) -> [u8; 3] {
        let output = Command::new(ffmpeg())
            .args(["-hide_banner", "-loglevel", "error", "-i"])
            .arg(path)
            .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .output()
            .unwrap();
        assert!(output.status.success());
        output.stdout[..3].try_into().unwrap()
    }

    #[test]
    fn cold_and_warm_chunks_reuse_completed_output() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let first = chunk(&fixture, 0).unwrap();
        assert_eq!(first.frame_count, 48);
        assert_eq!(first.start_seconds, 0.0);
        let modified = fs::metadata(&first.path).unwrap().modified().unwrap();
        let bytes = fs::read(&first.path).unwrap();
        let second = chunk(&fixture, 0).unwrap();
        assert_eq!(first.path, second.path);
        assert_eq!(
            modified,
            fs::metadata(&second.path).unwrap().modified().unwrap()
        );
        assert_eq!(bytes, fs::read(second.path).unwrap());
        assert!(
            !first
                .path
                .with_file_name("chunk-00000000000000000001.ts")
                .exists()
        );
    }

    #[test]
    fn random_chunks_have_correct_content_and_stop_at_eof() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let second = chunk(&fixture, 2).unwrap();
        assert_eq!(second.start_seconds, 4.0);
        assert_eq!(second.frame_count, 48);
        let pixel = first_pixel(&second.path);
        assert!(
            pixel[2] > 200 && pixel[0] < 20 && pixel[1] < 20,
            "{pixel:?}"
        );
        let final_chunk = chunk(&fixture, 4).unwrap();
        assert_eq!(final_chunk.frame_count, 36);
        let pixel = first_pixel(&final_chunk.path);
        assert!(pixel[1] > 90 && pixel[0] < 20 && pixel[2] < 20, "{pixel:?}");
        assert!(chunk(&fixture, 5).is_none());
        assert!(chunk(&fixture, 100).is_none());
    }

    #[test]
    fn changed_source_does_not_reuse_stale_chunk() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let first = chunk(&fixture, 0).unwrap();
        fixture.make_source("yellow");
        File::options()
            .write(true)
            .open(fixture.source())
            .unwrap()
            .set_times(
                fs::FileTimes::new().set_modified(SystemTime::now() + Duration::from_secs(2)),
            )
            .unwrap();
        let second = chunk(&fixture, 0).unwrap();
        assert_ne!(first.path, second.path);
        let pixel = first_pixel(&second.path);
        assert!(
            pixel[0] > 200 && pixel[1] > 200 && pixel[2] < 20,
            "{pixel:?}"
        );
    }

    #[test]
    fn cancelling_encoder_removes_partial_outputs_and_reaps_child() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        let process = Arc::new(Mutex::new(None));
        let worker_cancelled = Arc::clone(&cancelled);
        let worker_process = Arc::clone(&process);
        let cache = fixture.cache();
        let source = fixture.source();
        let worker = thread::spawn(move || {
            cache.ensure_chunk(
                &source,
                0,
                ProxySize {
                    width: 1920,
                    height: 1080,
                },
                &worker_cancelled,
                &worker_process,
            )
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if process.lock().unwrap().is_some() {
                cancelled.store(true, Ordering::Relaxed);
                break;
            }
            assert!(
                Instant::now() < deadline && !worker.is_finished(),
                "encoder was not observed"
            );
            thread::sleep(Duration::from_millis(1));
        }
        assert!(worker.join().unwrap().unwrap_err().contains("取消"));
        assert!(process.lock().unwrap().is_none());
        for directory in fs::read_dir(fixture.0.join("cache")).unwrap() {
            assert_eq!(fs::read_dir(directory.unwrap().path()).unwrap().count(), 0);
        }
        assert!(chunk(&fixture, 0).is_some());
    }

    #[test]
    fn simultaneous_requests_share_one_completed_chunk() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let barrier = Arc::new(std::sync::Barrier::new(3));
        let workers: Vec<_> = (0..3)
            .map(|_| {
                let barrier = Arc::clone(&barrier);
                let cache = fixture.cache();
                let source = fixture.source();
                thread::spawn(move || {
                    barrier.wait();
                    let process = Mutex::new(None);
                    let chunk = cache
                        .ensure_chunk(&source, 0, size(), &AtomicBool::new(false), &process)
                        .unwrap()
                        .unwrap();
                    assert!(process.lock().unwrap().is_none());
                    let modified = fs::metadata(&chunk.path).unwrap().modified().unwrap();
                    (chunk, modified)
                })
            })
            .collect();
        let chunks: Vec<_> = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect();
        assert!(chunks.iter().all(|(chunk, modified)| {
            chunk.path == chunks[0].0.path && *modified == chunks[0].1
        }));
    }

    #[test]
    fn eviction_preserves_active_chunks_and_unrelated_files() {
        let root = std::env::temp_dir().join(format!(
            "folder-proxy-eviction-{}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        let fixture = Fixture(root);
        let directory = fixture.0.join("source-0123456789abcdef");
        fs::create_dir_all(&directory).unwrap();
        let directory = directory.canonicalize().unwrap();
        let path = directory.join("chunk-00000000000000000000.ts");
        let file = File::create(&path).unwrap();
        file.set_len(CACHE_LIMIT + 1).unwrap();
        file.set_times(
            fs::FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(120)),
        )
        .unwrap();
        fs::write(path.with_extension("meta"), "fixture").unwrap();
        let unrelated = directory.join("keep.txt");
        fs::write(&unrelated, "unrelated").unwrap();
        let lease = lease_for(&path).unwrap();
        let cache = ProxyCache::new(fixture.0.clone());
        cache.cleanup();
        assert!(path.exists());
        drop(lease);
        cache.cleanup();
        assert!(!path.exists());
        assert!(!path.with_extension("meta").exists());
        assert_eq!(fs::read_to_string(unrelated).unwrap(), "unrelated");
    }
}
