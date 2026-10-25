//! Input-side FFmpeg options. Keep frames in system memory for the existing
//! scale/pad filters and RGBA views; do not request GPU-only output surfaces.
use crate::preferences::AccelerationMode;
use crate::proxy::{CHUNK_FRAMES, ProxySize};
use crate::proxy_process::{self, Files, FrameOutput, Limits, Permit};
use std::path::Path;
use std::process::Command;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

/// Shared output dimensions for thumbnail decoding and image presentation.
pub const THUMBNAIL_SIZE: [usize; 2] = [112, 63];
const THUMBNAIL_RGB_BYTES: usize = THUMBNAIL_SIZE[0] * THUMBNAIL_SIZE[1] * 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoDecoder {
    D3d11va,
    VideoToolbox,
    Software,
}

/// Cancellable, bounded frame delivery with the same admission and deferred
/// cleanup as encoders. No pipe reader or unbounded Child::wait is left behind.
pub struct FrameReader<'a> {
    output: FrameOutput<'a>,
    frame_bytes: usize,
    timeout: Duration,
}

impl<'a> FrameReader<'a> {
    /// None means hardware contention; the caller can immediately use software.
    pub fn open(
        path: &Path,
        size: ProxySize,
        frames: u64,
        decoder: VideoDecoder,
        cancelled: &'a AtomicBool,
        process: &'a Mutex<Option<std::process::Child>>,
    ) -> Result<Option<Self>, String> {
        let frame_bytes = size
            .width
            .checked_mul(size.height)
            .and_then(|n| n.checked_mul(4))
            .ok_or("代理帧大小无效")?;
        if frame_bytes == 0 || frames == 0 || frames > CHUNK_FRAMES {
            return Err("代理视频分块无效".into());
        }
        let max_bytes = (frame_bytes as u64)
            .checked_mul(frames)
            .ok_or("代理分块大小无效")?;
        let Some(permit) = Permit::acquire(cancelled, decoder.is_hardware())? else {
            return Ok(None);
        };
        let mut command = Command::new(crate::media_tools::executable("ffmpeg"));
        decoder.append_args(&mut command);
        command
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-nostdin",
                "-threads",
                "2",
                "-i",
            ])
            .arg(path)
            .args([
                "-map",
                "0:v:0",
                "-an",
                "-sn",
                "-dn",
                "-fps_mode",
                "passthrough",
                "-threads",
                "2",
                "-frames:v",
            ])
            .arg(frames.to_string())
            .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"]);
        let files = Files::new(&std::env::temp_dir().join("folder-frames"))?;
        Ok(Some(Self {
            output: FrameOutput::spawn(command, files, permit, cancelled, process, max_bytes)?,
            frame_bytes,
            timeout: Duration::from_secs(if decoder.is_hardware() { 5 } else { 30 }),
        }))
    }

    pub fn read_frame(&mut self, rgba: &mut [u8]) -> Result<(), String> {
        if rgba.len() != self.frame_bytes {
            return Err("代理帧大小不匹配".into());
        }
        self.output.read_frame(rgba, self.timeout)
    }

    fn read_frame_with_clock(
        &mut self,
        rgba: &mut [u8],
        elapsed: &dyn Fn() -> Duration,
    ) -> Result<(), String> {
        if rgba.len() != self.frame_bytes {
            return Err("代理帧大小不匹配".into());
        }
        self.output
            .read_frame_with_clock(rgba, self.timeout, elapsed)
    }

    fn poll(&mut self) -> Result<bool, String> {
        self.output.poll()
    }

    pub fn finish(&mut self) -> Result<(), String> {
        self.output.finish(self.timeout)
    }

    fn finish_with_clock(&mut self, elapsed: &dyn Fn() -> Duration) -> Result<(), String> {
        self.output.finish_with_clock(self.timeout, elapsed)
    }
}

/// Decode a bounded cached chunk, retrying hardware failures in software.
/// Recovery consumes already delivered frames without replaying them, including
/// failures discovered while paused or while validating the decoder's exit.
pub struct CachedFrameReader<'a> {
    reader: Option<FrameReader<'a>>,
    open: Box<dyn Fn(VideoDecoder) -> Result<Option<FrameReader<'a>>, String> + Send + 'a>,
    cancelled: &'a AtomicBool,
    decoder: VideoDecoder,
    frames_read: u64,
}

impl<'a> CachedFrameReader<'a> {
    pub fn open(
        path: &'a Path,
        size: ProxySize,
        frames: u64,
        mode: AccelerationMode,
        cancelled: &'a AtomicBool,
        process: &'a Mutex<Option<std::process::Child>>,
    ) -> Result<Self, String> {
        Self::with_opener(
            VideoDecoder::candidates(mode)[0],
            cancelled,
            move |decoder| FrameReader::open(path, size, frames, decoder, cancelled, process),
        )
    }

    fn with_opener(
        mut decoder: VideoDecoder,
        cancelled: &'a AtomicBool,
        open: impl Fn(VideoDecoder) -> Result<Option<FrameReader<'a>>, String> + Send + 'a,
    ) -> Result<Self, String> {
        check_cancelled(cancelled)?;
        let reader = match open(decoder) {
            Ok(Some(reader)) => reader,
            result if decoder.is_hardware() => {
                check_cancelled(cancelled)?;
                drop(result);
                decoder = VideoDecoder::Software;
                open(decoder)?.ok_or("软件解码资源不可用")?
            }
            Err(error) => return Err(error),
            Ok(None) => return Err("软件解码资源不可用".into()),
        };
        Ok(Self {
            reader: Some(reader),
            open: Box::new(open),
            cancelled,
            decoder,
            frames_read: 0,
        })
    }

    fn reader(&mut self) -> Result<&mut FrameReader<'a>, String> {
        self.reader.as_mut().ok_or("代理解码器已关闭".into())
    }

    fn recover(&mut self, error: String, elapsed: &dyn Fn() -> Duration) -> Result<(), String> {
        check_cancelled(self.cancelled)?;
        if !self.decoder.is_hardware() {
            return Err(error);
        }
        // Drop uses bounded kill/reap; a deferred child retains its own files
        // and permit while this new software attempt receives separate ones.
        self.reader.take();
        self.decoder = VideoDecoder::Software;
        self.reader = Some((self.open)(self.decoder)?.ok_or("软件解码资源不可用")?);
        let mut discard = vec![0; self.reader()?.frame_bytes];
        for _ in 0..self.frames_read {
            check_cancelled(self.cancelled)?;
            self.reader()?
                .read_frame_with_clock(&mut discard, elapsed)
                .map_err(|error| format!("软件解码回退失败：{error}"))?;
        }
        Ok(())
    }

    pub fn read_frame(
        &mut self,
        rgba: &mut [u8],
        elapsed: &dyn Fn() -> Duration,
    ) -> Result<(), String> {
        check_cancelled(self.cancelled)?;
        if rgba.len() != self.reader()?.frame_bytes {
            return Err("代理帧大小不匹配".into());
        }
        if let Err(error) = self.reader()?.read_frame_with_clock(rgba, elapsed) {
            self.recover(error, elapsed)?;
            self.reader()?.read_frame_with_clock(rgba, elapsed)?;
        }
        self.frames_read += 1;
        Ok(())
    }

    /// Poll without consuming a frame, allowing paused playback to release a
    /// completed decoder's hardware permit while retaining its buffered pixels.
    pub fn poll(&mut self, elapsed: &dyn Fn() -> Duration) -> Result<bool, String> {
        check_cancelled(self.cancelled)?;
        match self.reader()?.poll() {
            Ok(done) => Ok(done),
            Err(error) => {
                self.recover(error, elapsed)?;
                self.reader()?.poll()
            }
        }
    }

    pub fn finish(&mut self, elapsed: &dyn Fn() -> Duration) -> Result<(), String> {
        check_cancelled(self.cancelled)?;
        if let Err(error) = self.reader()?.finish_with_clock(elapsed) {
            self.recover(error, elapsed)?;
            self.reader()?.finish_with_clock(elapsed)?;
        }
        Ok(())
    }
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) {
        Err("代理解码已取消".into())
    } else {
        Ok(())
    }
}

/// One bounded thumbnail request, with GPU admission shared with encoders.
pub fn thumbnail(path: &Path, mode: AccelerationMode) -> Result<Vec<u8>, String> {
    let [width, height] = THUMBNAIL_SIZE;
    let filter = format!(
        "scale={width}:{height}:force_original_aspect_ratio=decrease,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2"
    );
    let cancel = AtomicBool::new(false);
    let process = Mutex::new(None);
    let mut last_error = "无法读取视频缩略图".to_string();
    for &decoder in VideoDecoder::candidates(mode) {
        let Some(permit) = Permit::acquire(&cancel, decoder.is_hardware())? else {
            continue;
        };
        let mut command = Command::new(crate::media_tools::executable("ffmpeg"));
        decoder.append_args(&mut command);
        command
            .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
            .arg(path)
            .args([
                "-map",
                "0:v:0",
                "-an",
                "-sn",
                "-dn",
                "-frames:v",
                "1",
                "-vf",
                &filter,
                "-threads",
                "2",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgb24",
                "-",
            ]);
        let result = proxy_process::run(
            command,
            Files::new(&std::env::temp_dir().join("folder-thumbnail"))?,
            permit,
            &cancel,
            &process,
            Limits {
                wall: Duration::from_secs(if decoder.is_hardware() { 5 } else { 30 }),
                stalled: None,
                stdout_bytes: THUMBNAIL_RGB_BYTES,
            },
            || {},
        );
        match result {
            Ok(completed)
                if completed.status.success() && completed.stdout.len() == THUMBNAIL_RGB_BYTES =>
            {
                return Ok(completed.stdout.clone());
            }
            Ok(completed) => {
                last_error = format!(
                    "视频缩略图解码失败：{}",
                    String::from_utf8_lossy(&completed.stderr).trim()
                )
            }
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

impl VideoDecoder {
    pub fn candidates(mode: AccelerationMode) -> &'static [Self] {
        if mode == AccelerationMode::Hardware && cfg!(target_os = "windows") {
            &[Self::D3d11va, Self::Software]
        } else if mode == AccelerationMode::Hardware && cfg!(target_os = "macos") {
            &[Self::VideoToolbox, Self::Software]
        } else {
            &[Self::Software]
        }
    }

    pub fn is_hardware(self) -> bool {
        self != Self::Software
    }

    /// Must be appended before the corresponding `-i` argument.
    pub fn append_args(self, command: &mut Command) {
        command.args([
            "-hwaccel",
            match self {
                Self::D3d11va => "d3d11va",
                Self::VideoToolbox => "videotoolbox",
                Self::Software => "none",
            },
        ]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn software_never_attempts_hardware_and_hardware_retains_fallback() {
        assert_eq!(
            VideoDecoder::candidates(AccelerationMode::Software),
            &[VideoDecoder::Software]
        );
        let candidates = VideoDecoder::candidates(AccelerationMode::Hardware);
        assert_eq!(candidates.last(), Some(&VideoDecoder::Software));
        assert_eq!(candidates.contains(&VideoDecoder::D3d11va), cfg!(windows));
    }

    #[cfg(unix)]
    mod recovery {
        use super::*;
        use std::fs;
        use std::path::PathBuf;
        use std::sync::atomic::AtomicU64;
        use std::time::Instant;

        static NEXT: AtomicU64 = AtomicU64::new(0);

        struct Fixture(PathBuf);

        impl Fixture {
            fn new() -> Self {
                let path = std::env::temp_dir().join(format!(
                    "folder-decode-recovery-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                fs::create_dir(&path).unwrap();
                Self(path)
            }
        }

        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        #[derive(Clone, Copy, Debug)]
        enum Failure {
            Open,
            Read,
            Poll,
            Finish,
            FinishTimeout,
        }

        #[test]
        fn hardware_failures_recover_without_replaying_delivered_frames() {
            for failure in [
                Failure::Open,
                Failure::Read,
                Failure::Poll,
                Failure::Finish,
                Failure::FinishTimeout,
            ] {
                let fixture = Fixture::new();
                let cancel = AtomicBool::new(false);
                let slot = Mutex::new(None);
                let attempts = Mutex::new(Vec::new());
                let admission = proxy_process::isolated_admission();
                let release = fixture.0.join("release");
                let started = Instant::now();
                let clock = || started.elapsed();
                let mut reader = CachedFrameReader::with_opener(
                    VideoDecoder::VideoToolbox,
                    &cancel,
                    |decoder| {
                        attempts.lock().unwrap().push(decoder);
                        if decoder.is_hardware() && matches!(failure, Failure::Open) {
                            return Err("injected hardware startup failure".into());
                        }
                        let script = if !decoder.is_hardware() {
                            "printf aaaabbbbcccc"
                        } else {
                            match failure {
                                Failure::Open => unreachable!(),
                                Failure::Read | Failure::Poll => {
                                    "printf aaaa; while [ ! -f \"$RELEASE\" ]; do sleep 0.01; done; exit 7"
                                }
                                Failure::Finish => {
                                    "printf aaaabbbbcccc; while [ ! -f \"$RELEASE\" ]; do sleep 0.01; done; exit 7"
                                }
                                Failure::FinishTimeout => "printf aaaabbbbcccc; exec sleep 30",
                            }
                        };
                        let mut command = Command::new("sh");
                        command.args(["-c", script]).env("RELEASE", &release);
                        Ok(Some(FrameReader {
                            output: FrameOutput::spawn(
                                command,
                                Files::new(&fixture.0.join("attempt"))?,
                                admission(&cancel, decoder.is_hardware())?.unwrap(),
                                &cancel,
                                &slot,
                                12,
                            )?,
                            frame_bytes: 4,
                            timeout: Duration::from_secs(5),
                        }))
                    },
                )
                .unwrap();
                let mut frame = [0; 4];
                reader.read_frame(&mut frame, &clock).unwrap();
                assert_eq!(&frame, b"aaaa", "{failure:?}");
                if matches!(failure, Failure::Read | Failure::Poll) {
                    fs::write(&release, b"release").unwrap();
                }
                if matches!(failure, Failure::Poll) {
                    let deadline = Instant::now() + Duration::from_secs(5);
                    while reader.decoder.is_hardware() {
                        reader.poll(&clock).unwrap();
                        assert!(Instant::now() < deadline, "hardware failure was not polled");
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    assert_eq!(reader.frames_read, 1);
                }
                reader.read_frame(&mut frame, &clock).unwrap();
                assert_eq!(&frame, b"bbbb", "{failure:?}");
                reader.read_frame(&mut frame, &clock).unwrap();
                assert_eq!(&frame, b"cccc", "{failure:?}");
                fs::write(&release, b"release").unwrap();
                if matches!(failure, Failure::FinishTimeout) {
                    // Only the intentionally stuck exit gets a short deadline;
                    // process startup and all reads keep their normal allowance.
                    reader.reader().unwrap().timeout = Duration::from_millis(300);
                }
                reader.finish(&clock).unwrap();
                assert_eq!(reader.frames_read, 3);
                assert_eq!(
                    *attempts.lock().unwrap(),
                    [VideoDecoder::VideoToolbox, VideoDecoder::Software],
                    "{failure:?}"
                );
                assert!(slot.lock().unwrap().is_none());
                drop(reader);
            }
        }

        #[test]
        fn cancelled_hardware_startup_never_opens_software() {
            let cancel = AtomicBool::new(false);
            let attempts = Mutex::new(Vec::new());
            let result =
                CachedFrameReader::with_opener(VideoDecoder::VideoToolbox, &cancel, |decoder| {
                    attempts.lock().unwrap().push(decoder);
                    cancel.store(true, Ordering::Release);
                    Err("startup interrupted".into())
                });
            assert!(result.err().unwrap().contains("取消"));
            assert_eq!(*attempts.lock().unwrap(), [VideoDecoder::VideoToolbox]);
        }

        #[test]
        fn cancellation_after_a_frame_does_not_retry_hardware() {
            let fixture = Fixture::new();
            let cancel = AtomicBool::new(false);
            let slot = Mutex::new(None);
            let attempts = Mutex::new(Vec::new());
            let admission = proxy_process::isolated_admission();
            let mut reader =
                CachedFrameReader::with_opener(VideoDecoder::VideoToolbox, &cancel, |decoder| {
                    attempts.lock().unwrap().push(decoder);
                    let mut command = Command::new("sh");
                    command.args(["-c", "printf aaaa; exec sleep 30"]);
                    Ok(Some(FrameReader {
                        output: FrameOutput::spawn(
                            command,
                            Files::new(&fixture.0.join("attempt"))?,
                            admission(&cancel, decoder.is_hardware())?.unwrap(),
                            &cancel,
                            &slot,
                            8,
                        )?,
                        frame_bytes: 4,
                        timeout: Duration::from_secs(5),
                    }))
                })
                .unwrap();
            let started = Instant::now();
            let clock = || started.elapsed();
            reader.read_frame(&mut [0; 4], &clock).unwrap();
            cancel.store(true, Ordering::Release);
            assert!(
                reader
                    .read_frame(&mut [0; 4], &clock)
                    .unwrap_err()
                    .contains("取消")
            );
            assert!(reader.poll(&clock).unwrap_err().contains("取消"));
            assert!(reader.finish(&clock).unwrap_err().contains("取消"));
            assert_eq!(*attempts.lock().unwrap(), [VideoDecoder::VideoToolbox]);
            drop(reader);
            assert!(slot.lock().unwrap().is_none());
        }
    }
}
