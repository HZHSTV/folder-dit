//! Small, reusable video proxies generated only when a playback position needs them.

use crate::preferences::VideoPreferences;
use crate::proxy_encoder::{self, ProxyEncoder};
use crate::proxy_process::{self, Files, Limits, Permit};
use crate::video_decode::VideoDecoder;
use std::collections::HashMap;
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Child;
#[cfg(test)]
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::thread;
use std::time::{Duration, SystemTime};

pub const CHUNK_SECONDS: f64 = 2.0;
pub const PROXY_FPS: f64 = 24.0;
pub const CHUNK_FRAMES: u64 = (CHUNK_SECONDS * PROXY_FPS) as u64;
const PROXY_CRF: u8 = 32;
const PROXY_MAX_RATE_KBPS: u32 = 500;
const PROXY_BUFFER_KBITS: u32 = 1000;
const FORMAT_VERSION: &str = "folder-dit-proxy-v5-video-modes";
const CACHE_LIMIT: u64 = 512 * 1024 * 1024;
const IDLE_CHUNK_RESERVE: u64 = 1024 * 1024;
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
    video: VideoPreferences,
    revision: Arc<AtomicU64>,
}

pub(crate) enum IdleChunkResult {
    Ready(Option<ProxyChunk>),
    CacheFull,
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
    video: VideoPreferences,
}

impl SourceIdentity {
    fn read(source: &Path, size: ProxySize, video: VideoPreferences) -> Result<Self, String> {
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
            video,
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
        Self::with_video_preferences(root, VideoPreferences::default())
    }

    pub fn with_video_preferences(root: PathBuf, video: VideoPreferences) -> Self {
        Self {
            root,
            video,
            revision: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn video_preferences(&self) -> VideoPreferences {
        self.video
    }

    /// A cheap change signal; inspect ranges on a worker when this changes.
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    /// Completed source-relative intervals for this exact source and resolution.
    /// This touches the filesystem and must not run on the GUI update path.
    pub fn completed_ranges(
        &self,
        source: &Path,
        size: ProxySize,
    ) -> Result<Vec<(f64, f64)>, String> {
        let identity = SourceIdentity::read(source, size, self.video)?;
        let directory = self.root.join(identity.key());
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(format!("无法读取代理缓存：{error}")),
        };
        let marker = identity.marker();
        let mut intervals = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            let Some(index) = chunk_index(&entry.file_name().to_string_lossy()) else {
                continue;
            };
            if !entry.file_type().is_ok_and(|kind| kind.is_file())
                || !entry.metadata().is_ok_and(|metadata| metadata.len() > 0)
            {
                continue;
            }
            if let Some(frames) = read_marker(&entry.path().with_extension("meta"), &marker)
                .filter(|frames| *frames > 0)
            {
                let start = index as f64 * CHUNK_SECONDS;
                intervals.push((start, start + frames as f64 / PROXY_FPS));
            }
        }
        if SourceIdentity::read(source, size, self.video)? != identity {
            return Err("读取缓存范围时源文件发生变化".into());
        }
        intervals.sort_by(|left, right| left.0.total_cmp(&right.0));
        let mut ranges: Vec<(f64, f64)> = Vec::new();
        for (start, end) in intervals {
            if let Some(last) = ranges.last_mut()
                && start <= last.1 + 1e-6
            {
                last.1 = last.1.max(end);
            } else {
                ranges.push((start, end));
            }
        }
        Ok(ranges)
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
        match self.ensure_chunk_mode(source, index, size, cancelled, process, false)? {
            IdleChunkResult::Ready(chunk) => Ok(chunk),
            IdleChunkResult::CacheFull => Err("代理缓存空间不足".into()),
        }
    }

    pub(crate) fn ensure_idle_chunk(
        &self,
        source: &Path,
        index: u64,
        size: ProxySize,
        cancelled: &AtomicBool,
        process: &Mutex<Option<Child>>,
    ) -> Result<IdleChunkResult, String> {
        self.ensure_chunk_mode(source, index, size, cancelled, process, true)
    }

    fn ensure_chunk_mode(
        &self,
        source: &Path,
        index: u64,
        size: ProxySize,
        cancelled: &AtomicBool,
        process: &Mutex<Option<Child>>,
        idle: bool,
    ) -> Result<IdleChunkResult, String> {
        check_cancelled(cancelled)?;
        if size.width == 0
            || size.height == 0
            || !size.width.is_multiple_of(2)
            || !size.height.is_multiple_of(2)
            || size.width > 8192
            || size.height > 8192
        {
            return Err("代理尺寸必须是正偶数且不超过 8192".into());
        }
        let identity = SourceIdentity::read(source, size, self.video)?;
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
        if SourceIdentity::read(source, size, self.video)? != identity {
            return Err("源文件在等待代理期间发生变化，请重试".into());
        }
        let lease = lease_for(&path)?;
        let marker = identity.marker();
        if let Some(frames) = read_marker(&marker_path, &marker) {
            if frames == 0 {
                return Ok(IdleChunkResult::Ready(None));
            }
            if fs::metadata(&path).is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0) {
                return Ok(IdleChunkResult::Ready(Some(ProxyChunk {
                    path,
                    start_seconds: index as f64 * CHUNK_SECONDS,
                    frame_count: frames,
                    _lease: lease,
                })));
            }
        }
        // A completed short chunk establishes EOF without another FFmpeg process.
        if index > 0 {
            let previous = directory.join(format!("chunk-{:020}.meta", index - 1));
            if read_marker(&previous, &marker).is_some_and(|frames| frames < CHUNK_FRAMES) {
                return Ok(IdleChunkResult::Ready(None));
            }
        }
        if idle && !self.has_idle_capacity(IDLE_CHUNK_RESERVE)? {
            return Ok(IdleChunkResult::CacheFull);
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
            self.video,
        )?;
        check_cancelled(cancelled)?;
        if SourceIdentity::read(source, size, self.video)? != identity {
            return Err("源文件在代理生成期间发生变化，请重试".into());
        }
        if idle && frames > 0 {
            let length = fs::metadata(&temporary.path)
                .map_err(|error| error.to_string())?
                .len();
            if !self.has_idle_capacity(length)? {
                return Ok(IdleChunkResult::CacheFull);
            }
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
        writeln!(file, "{marker}{frames}").map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        check_cancelled(cancelled)?;
        fs::rename(&marker_temporary.path, &marker_path).map_err(|error| error.to_string())?;
        publication.armed = false;
        self.revision.fetch_add(1, Ordering::Release);
        if !idle {
            self.cleanup();
        }
        if frames == 0 {
            Ok(IdleChunkResult::Ready(None))
        } else {
            Ok(IdleChunkResult::Ready(Some(ProxyChunk {
                path,
                start_seconds: index as f64 * CHUNK_SECONDS,
                frame_count: frames,
                _lease: lease,
            })))
        }
    }

    fn has_idle_capacity(&self, reserve: u64) -> Result<bool, String> {
        let directories = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
            Err(error) => return Err(format!("无法检查代理缓存空间：{error}")),
        };
        let mut total = 0_u64;
        for directory in directories {
            let directory = directory.map_err(|error| error.to_string())?;
            if !source_directory_name(&directory.file_name().to_string_lossy())
                || !directory
                    .file_type()
                    .map_err(|error| error.to_string())?
                    .is_dir()
            {
                continue;
            }
            for entry in fs::read_dir(directory.path()).map_err(|error| error.to_string())? {
                let entry = entry.map_err(|error| error.to_string())?;
                if chunk_index(&entry.file_name().to_string_lossy()).is_some()
                    && entry
                        .file_type()
                        .map_err(|error| error.to_string())?
                        .is_file()
                {
                    total = total
                        .saturating_add(entry.metadata().map_err(|error| error.to_string())?.len());
                }
            }
        }
        Ok(total.saturating_add(reserve) <= CACHE_LIMIT)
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
                self.revision.fetch_add(1, Ordering::Release);
            }
        }
    }
}

fn source_directory_name(name: &str) -> bool {
    name.len() == 23
        && name.starts_with("source-")
        && name[7..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn chunk_index(name: &str) -> Option<u64> {
    (name.len() == 29
        && name.starts_with("chunk-")
        && name.ends_with(".ts")
        && name[6..26].bytes().all(|byte| byte.is_ascii_digit()))
    .then(|| name[6..26].parse().ok())
    .flatten()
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
    video: VideoPreferences,
) -> Result<u64, String> {
    let executable = crate::media_tools::executable("ffmpeg");
    encode_chunk_with_limits(
        EncodeRequest {
            source,
            destination,
            index,
            size,
            cancelled,
            process,
            executable: &executable,
            video,
        },
        Limits::encode,
        |hardware| Permit::acquire(cancelled, hardware),
    )
}

#[derive(Clone, Copy)]
struct EncodeRequest<'a> {
    source: &'a Path,
    destination: &'a Path,
    index: u64,
    size: ProxySize,
    cancelled: &'a AtomicBool,
    process: &'a Mutex<Option<Child>>,
    executable: &'a std::ffi::OsStr,
    video: VideoPreferences,
}

fn encode_chunk_with_limits(
    request: EncodeRequest<'_>,
    limits: impl Fn(bool) -> Limits,
    acquire: impl Fn(bool) -> Result<Option<Permit>, String>,
) -> Result<u64, String> {
    let EncodeRequest {
        cancelled,
        process,
        executable,
        video,
        ..
    } = request;
    let mut hardware_busy = false;
    for encoder in proxy_encoder::candidates_for_mode(executable, cancelled, process, video.encode)?
    {
        for &decoder in VideoDecoder::candidates(video.decode) {
            check_cancelled(cancelled)?;
            let hardware = encoder.is_hardware() || decoder.is_hardware();
            if hardware && hardware_busy {
                continue;
            }
            let Some(permit) = acquire(hardware)? else {
                hardware_busy = true;
                continue;
            };
            if encoder.is_hardware() && proxy_encoder::has_failed(executable, encoder) {
                continue;
            }
            match encode_chunk_using(request, encoder, decoder, permit, limits(hardware)) {
                Ok(frames) => return Ok(frames),
                Err(error) => {
                    // Cancellation is never a hardware failure and must not start
                    // another process. Each encoder owns a distinct staging path,
                    // including an old attempt awaiting deferred reaping.
                    check_cancelled(cancelled)?;
                    // Retry with software decoding before blaming the encoder.
                    // A codec/profile unsupported by D3D11VA is source-specific.
                    if decoder.is_hardware() {
                        continue;
                    }
                    if encoder == ProxyEncoder::Software {
                        return Err(error);
                    }
                    proxy_encoder::mark_failed(executable, encoder);
                }
            }
        }
    }
    Err("没有可用的代理编码器".into())
}

fn encode_chunk_using(
    request: EncodeRequest<'_>,
    encoder: ProxyEncoder,
    decoder: VideoDecoder,
    permit: Permit,
    limits: Limits,
) -> Result<u64, String> {
    let EncodeRequest {
        source,
        destination,
        index,
        size,
        cancelled,
        process,
        executable,
        ..
    } = request;
    let filter = format!(
        "fps={PROXY_FPS},scale={}:{}:force_original_aspect_ratio=decrease,pad={}:{}:(ow-iw)/2:(oh-ih)/2,setsar=1,setpts=PTS-STARTPTS",
        size.width, size.height, size.width, size.height
    );
    let files = Files::new(destination)?;
    let mut command = crate::media_tools::command(executable);
    decoder.append_args(&mut command);
    command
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
        .arg(CHUNK_FRAMES.to_string());
    encoder.append_args(
        &mut command,
        PROXY_CRF,
        PROXY_MAX_RATE_KBPS,
        PROXY_BUFFER_KBITS,
    );
    command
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
        .arg(&files.output);
    let completed = proxy_process::run(command, files, permit, cancelled, process, limits, || {
        if !decoder.is_hardware() {
            proxy_encoder::mark_failed(executable, encoder)
        }
    })?;
    check_cancelled(cancelled)?;
    let result = (|| {
        if !completed.status.success() {
            return Err(format!(
                "代理编码失败（{}）：{}",
                completed.status,
                String::from_utf8_lossy(&completed.stderr).trim()
            ));
        }
        let progress = String::from_utf8_lossy(&completed.stdout);
        let mut frames = 0;
        let mut complete = false;
        for line in progress.lines() {
            if let Some(value) = line
                .strip_prefix("frame=")
                .and_then(|value| value.trim().parse::<u64>().ok())
            {
                frames = value;
            }
            complete |= line == "progress=end";
        }
        if !complete {
            return Err("代理编码进度没有完成标记".into());
        }
        if frames > CHUNK_FRAMES {
            return Err("代理片段超过预定长度".into());
        }
        check_cancelled(cancelled)?;
        fs::rename(&completed.files.output, destination)
            .map_err(|error| format!("无法暂存代理片段：{error}"))?;
        Ok(frames)
    })();
    // Completed retains the hardware permit through validation/quarantine.
    if result.is_err() && !decoder.is_hardware() && !cancelled.load(Ordering::Acquire) {
        proxy_encoder::mark_failed(executable, encoder);
    }
    result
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
        crate::media_tools::executable("ffmpeg")
    }

    #[test]
    fn independent_video_modes_have_distinct_reusable_validated_chunks() {
        use crate::preferences::AccelerationMode::{Hardware, Software};
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let source_before = fs::read(fixture.source()).unwrap();
        let mut paths = std::collections::HashSet::new();
        for decode in [Software, Hardware] {
            for encode in [Software, Hardware] {
                let cache = ProxyCache::with_video_preferences(
                    fixture.0.join("cache"),
                    VideoPreferences { decode, encode },
                );
                let cancel = AtomicBool::new(false);
                let process = Mutex::new(None);
                let first = cache
                    .ensure_chunk(&fixture.source(), 0, size(), &cancel, &process)
                    .unwrap()
                    .unwrap();
                assert_eq!(first.frame_count, CHUNK_FRAMES);
                assert!(paths.insert(first.path.clone()));
                assert_eq!(
                    cache
                        .ensure_chunk(&fixture.source(), 0, size(), &cancel, &process)
                        .unwrap()
                        .unwrap()
                        .path,
                    first.path
                );
                assert_eq!(
                    cache.completed_ranges(&fixture.source(), size()).unwrap(),
                    vec![(0.0, 2.0)]
                );
                assert!(process.lock().unwrap().is_none());
                let pixel = first_pixel(&first.path);
                assert!(
                    pixel[0] > 200 && pixel[1] < 30 && pixel[2] < 30,
                    "{pixel:?}"
                );
            }
        }
        assert_eq!(fs::read(fixture.source()).unwrap(), source_before);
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

    #[cfg(target_os = "macos")]
    fn failing_hardware_wrapper(fixture: &Fixture, wait: bool) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let wrapper = fixture.0.join("ffmpeg-wrapper");
        let log = fixture.0.join("encoder-attempts");
        let quote = |value: &str| format!("'{}'", value.replace('\'', "'\\''"));
        let body = format!(
            "#!/bin/sh\nfor arg in \"$@\"; do\n  if [ \"$arg\" = -encoders ]; then\n    echo ' V..... h264_videotoolbox hardware'\n    exit 0\n  fi\n  if [ \"$arg\" = h264_videotoolbox ]; then\n    echo hardware >> {}\n    {}\n    exit 1\n  fi\n  if [ \"$arg\" = libx264 ]; then\n    echo software >> {}\n  fi\ndone\nexec {} \"$@\"\n",
            quote(&log.to_string_lossy()),
            if wait {
                "exec sleep 20"
            } else {
                "echo 'hardware unavailable' >&2"
            },
            quote(&log.to_string_lossy()),
            quote(&ffmpeg().to_string_lossy()),
        );
        fs::write(&wrapper, body).unwrap();
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
        wrapper
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn unavailable_hardware_falls_back_and_is_not_retried_for_every_chunk() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let executable = failing_hardware_wrapper(&fixture, false);
        let process = Mutex::new(None);
        let cancel = AtomicBool::new(false);
        let admission = proxy_process::isolated_admission();
        for index in 0..2 {
            let output = fixture.0.join(format!("fallback-{index}.ts"));
            let frames = encode_chunk_with_limits(
                EncodeRequest {
                    source: &fixture.source(),
                    destination: &output,
                    index,
                    size: size(),
                    cancelled: &cancel,
                    process: &process,
                    executable: executable.as_os_str(),
                    video: VideoPreferences {
                        decode: crate::preferences::AccelerationMode::Software,
                        ..VideoPreferences::default()
                    },
                },
                Limits::encode,
                |hardware| admission(&cancel, hardware),
            )
            .unwrap();
            assert_eq!(frames, CHUNK_FRAMES);
            assert!(fs::metadata(output).unwrap().len() > 0);
            assert!(process.lock().unwrap().is_none());
        }
        assert_eq!(
            fs::read_to_string(fixture.0.join("encoder-attempts")).unwrap(),
            "hardware\nsoftware\nsoftware\n"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn cancelling_hardware_does_not_start_software_fallback() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let executable = failing_hardware_wrapper(&fixture, true);
        let source = fixture.source();
        let destination = fixture.0.join("cancelled.ts");
        let cancelled = Arc::new(AtomicBool::new(false));
        let process = Arc::new(Mutex::new(None));
        let job_cancelled = Arc::clone(&cancelled);
        let job_process = Arc::clone(&process);
        let admission = proxy_process::isolated_admission();
        let worker = thread::spawn(move || {
            encode_chunk_with_limits(
                EncodeRequest {
                    source: &source,
                    destination: &destination,
                    index: 0,
                    size: size(),
                    cancelled: &job_cancelled,
                    process: &job_process,
                    executable: executable.as_os_str(),
                    video: VideoPreferences {
                        decode: crate::preferences::AccelerationMode::Software,
                        ..VideoPreferences::default()
                    },
                },
                Limits::encode,
                |hardware| admission(&job_cancelled, hardware),
            )
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let log = fixture.0.join("encoder-attempts");
        while !log.exists() {
            assert!(Instant::now() < deadline, "hardware attempt never started");
            thread::sleep(Duration::from_millis(5));
        }
        cancelled.store(true, Ordering::Release);
        assert!(worker.join().unwrap().unwrap_err().contains("取消"));
        assert!(process.lock().unwrap().is_none());
        assert_eq!(fs::read_to_string(log).unwrap(), "hardware\n");
    }

    #[cfg(target_os = "macos")]
    fn supervised_wrapper(fixture: &Fixture, stalled: bool) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = fixture.0.join("supervised-ffmpeg");
        let quote = |path: &Path| format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"));
        let hardware = if stalled {
            "while :; do printf 'frame=0\nout_time_us=0\nprogress=continue\n'; sleep 0.02; done"
                .to_string()
        } else {
            format!(
                "mkdir {lock} || exit 9\nsleep 0.1\nprintf packet > \"$output\"\nrmdir {lock}\nprintf 'frame=48\nprogress=end\n'\nexit 0",
                lock = quote(&fixture.0.join("hardware-active"))
            )
        };
        let body = format!(
            "#!/bin/sh\nfor output in \"$@\"; do :; done\nfor arg in \"$@\"; do\nif [ \"$arg\" = -encoders ]; then echo ' V..... h264_videotoolbox hardware'; exit 0; fi\nif [ \"$arg\" = h264_videotoolbox ]; then\necho hardware >> {log}\nprintf '%s\n' \"$output\" >> {paths}\n{hardware}\nfi\nif [ \"$arg\" = libx264 ]; then echo software >> {log}; printf '%s\n' \"$output\" >> {paths}; fi\ndone\nexec {ffmpeg} \"$@\"\n",
            log = quote(&fixture.0.join("attempts")),
            paths = quote(&fixture.0.join("attempt-paths")),
            ffmpeg = quote(Path::new(&ffmpeg()))
        );
        fs::write(&path, body).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn stalled_hardware_falls_back_on_distinct_paths_and_queued_worker_rechecks_failure() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let executable = supervised_wrapper(&fixture, true);
        let admission = Arc::new(proxy_process::isolated_admission());
        let mut workers = Vec::new();
        for index in 0..2 {
            let executable = executable.clone();
            let admission = Arc::clone(&admission);
            let source = fixture.source();
            let destination = fixture.0.join(format!("timeout-{index}.ts"));
            workers.push(thread::spawn(move || {
                let cancelled = AtomicBool::new(false);
                let frames = encode_chunk_with_limits(
                    EncodeRequest {
                        source: &source,
                        destination: &destination,
                        index,
                        size: size(),
                        cancelled: &cancelled,
                        process: &Mutex::new(None),
                        executable: executable.as_os_str(),
                        video: VideoPreferences {
                            decode: crate::preferences::AccelerationMode::Software,
                            ..VideoPreferences::default()
                        },
                    },
                    |hardware| {
                        if hardware {
                            Limits {
                                wall: Duration::from_secs(2),
                                stalled: Some(Duration::from_millis(300)),
                                stdout_bytes: 256 * 1024,
                            }
                        } else {
                            Limits::encode(false)
                        }
                    },
                    |hardware| admission(&cancelled, hardware),
                )
                .unwrap();
                assert_eq!(frames, CHUNK_FRAMES);
                assert!(fs::metadata(&destination).unwrap().len() > 0);
                let pixel = first_pixel(&destination);
                assert!(
                    pixel[0] > 200 && pixel[1] < 20 && pixel[2] < 20,
                    "{pixel:?}"
                );
            }));
            if index == 0 {
                let deadline = Instant::now() + Duration::from_secs(3);
                while !fixture.0.join("attempts").exists() {
                    assert!(Instant::now() < deadline);
                    thread::sleep(Duration::from_millis(5));
                }
            }
        }
        for worker in workers {
            worker.join().unwrap();
        }
        assert_eq!(
            fs::read_to_string(fixture.0.join("attempts")).unwrap(),
            "hardware\nsoftware\nsoftware\n"
        );
        let paths = fs::read_to_string(fixture.0.join("attempt-paths")).unwrap();
        let paths: Vec<_> = paths.lines().collect();
        assert_eq!(paths.len(), 3);
        assert_eq!(
            paths.iter().collect::<std::collections::HashSet<_>>().len(),
            3
        );
        assert!(paths.iter().all(|path| !Path::new(path).exists()));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn separate_sources_serialize_hardware_attempts() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let executable = supervised_wrapper(&fixture, false);
        let admission = Arc::new(proxy_process::isolated_admission());
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let workers: Vec<_> = (0..2)
            .map(|index| {
                let executable = executable.clone();
                let admission = Arc::clone(&admission);
                let barrier = Arc::clone(&barrier);
                let source = fixture.0.join(format!("source-{index}.mp4"));
                fs::copy(fixture.source(), &source).unwrap();
                let destination = fixture.0.join(format!("serialized-{index}.ts"));
                thread::spawn(move || {
                    barrier.wait();
                    let cancel = AtomicBool::new(false);
                    assert_eq!(
                        encode_chunk_with_limits(
                            EncodeRequest {
                                source: &source,
                                destination: &destination,
                                index: 0,
                                size: size(),
                                cancelled: &cancel,
                                process: &Mutex::new(None),
                                executable: executable.as_os_str(),
                                video: VideoPreferences {
                                    decode: crate::preferences::AccelerationMode::Software,
                                    ..VideoPreferences::default()
                                },
                            },
                            Limits::encode,
                            |hardware| admission(&cancel, hardware)
                        )
                        .unwrap(),
                        CHUNK_FRAMES
                    );
                    assert_eq!(fs::read(destination).unwrap(), b"packet");
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
        assert_eq!(
            fs::read_to_string(fixture.0.join("attempts")).unwrap(),
            "hardware\nhardware\n"
        );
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
        // Test subprocess cancellation independently of host GPU drivers, which
        // can delay a killed hardware process's exit beyond this test's bound.
        // Hardware admission/fallback has its own controlled-wrapper coverage.
        let cache = ProxyCache::with_video_preferences(
            fixture.0.join("cache"),
            VideoPreferences {
                decode: crate::preferences::AccelerationMode::Software,
                encode: crate::preferences::AccelerationMode::Software,
            },
        );
        let worker_cache = cache.clone();
        let requested_size = ProxySize {
            width: 1920,
            height: 1080,
        };
        let source = fixture.source();
        let worker = thread::spawn(move || {
            worker_cache.ensure_chunk(
                &source,
                0,
                requested_size,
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
        // Cancellation may hand a slow-exiting child to the background reaper.
        // Its staging files stay owned until exit, after the worker has returned.
        let cleanup_deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let remaining: Vec<_> = fs::read_dir(fixture.0.join("cache"))
                .unwrap()
                .flat_map(|directory| fs::read_dir(directory.unwrap().path()).unwrap())
                .map(|entry| entry.unwrap().path())
                .collect();
            if remaining.is_empty() {
                break;
            }
            assert!(
                Instant::now() < cleanup_deadline,
                "cancelled encoder files were not reaped: {remaining:?}"
            );
            thread::sleep(Duration::from_millis(20));
        }
        assert!(
            cache
                .ensure_chunk(
                    &fixture.source(),
                    0,
                    requested_size,
                    &AtomicBool::new(false),
                    &Mutex::new(None),
                )
                .unwrap()
                .is_some()
        );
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
    fn completed_ranges_use_current_identity_and_only_published_chunks() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let cache = fixture.cache();
        let clone = cache.clone();
        let cancelled = AtomicBool::new(false);
        let process = Mutex::new(None);
        assert!(
            cache
                .completed_ranges(&fixture.source(), size())
                .unwrap()
                .is_empty()
        );
        let first = cache
            .ensure_chunk(&fixture.source(), 0, size(), &cancelled, &process)
            .unwrap()
            .unwrap();
        assert_eq!(clone.revision(), 1);
        cache
            .ensure_chunk(&fixture.source(), 0, size(), &cancelled, &process)
            .unwrap();
        assert_eq!(clone.revision(), 1, "a cache hit is not a publication");
        cache
            .ensure_chunk(&fixture.source(), 1, size(), &cancelled, &process)
            .unwrap();
        cache
            .ensure_chunk(&fixture.source(), 4, size(), &cancelled, &process)
            .unwrap();
        let incomplete = first.path.with_file_name("chunk-00000000000000000002.ts");
        fs::write(&incomplete, b"unfinished transport stream").unwrap();
        fs::write(incomplete.with_extension("meta"), b"wrong identity\n48\n").unwrap();
        fs::write(
            first
                .path
                .with_file_name("chunk-00000000000000000003.partial"),
            b"partial",
        )
        .unwrap();
        assert_eq!(
            cache.completed_ranges(&fixture.source(), size()).unwrap(),
            vec![(0.0, 4.0), (8.0, 9.5)]
        );
        assert_eq!(clone.revision(), 3);
        File::options()
            .write(true)
            .open(fixture.source())
            .unwrap()
            .set_times(
                fs::FileTimes::new().set_modified(SystemTime::now() + Duration::from_secs(3)),
            )
            .unwrap();
        assert!(
            cache
                .completed_ranges(&fixture.source(), size())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn idle_budget_reuses_existing_chunks_but_never_encodes_or_evicts_when_full() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let cache = fixture.cache();
        let cancelled = AtomicBool::new(false);
        let process = Mutex::new(None);
        let first = cache
            .ensure_chunk(&fixture.source(), 0, size(), &cancelled, &process)
            .unwrap()
            .unwrap();
        let directory = fixture.0.join("cache/source-0123456789abcdef");
        fs::create_dir_all(&directory).unwrap();
        let filler = directory.join("chunk-00000000000000000000.ts");
        let file = File::create(&filler).unwrap();
        file.set_len(CACHE_LIMIT - IDLE_CHUNK_RESERVE + 1).unwrap();
        file.set_times(
            fs::FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(120)),
        )
        .unwrap();
        let revision = cache.revision();
        assert!(matches!(
            cache
                .ensure_idle_chunk(&fixture.source(), 0, size(), &cancelled, &process)
                .unwrap(),
            IdleChunkResult::Ready(Some(_))
        ));
        assert!(matches!(
            cache
                .ensure_idle_chunk(&fixture.source(), 1, size(), &cancelled, &process)
                .unwrap(),
            IdleChunkResult::CacheFull
        ));
        assert_eq!(cache.revision(), revision);
        assert!(first.path.exists() && filler.exists());
        assert!(process.lock().unwrap().is_none());
        assert_eq!(
            cache.completed_ranges(&fixture.source(), size()).unwrap(),
            vec![(0.0, 2.0)]
        );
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
        assert_eq!(cache.revision(), 0);
        drop(lease);
        cache.cleanup();
        assert!(!path.exists());
        assert!(!path.with_extension("meta").exists());
        assert_eq!(cache.revision(), 1);
        assert_eq!(fs::read_to_string(unrelated).unwrap(), "unrelated");
    }
}
