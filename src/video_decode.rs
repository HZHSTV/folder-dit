//! Input-side FFmpeg options. Keep frames in system memory for the existing
//! scale/pad filters and RGBA views; do not request GPU-only output surfaces.
use crate::preferences::AccelerationMode;
use crate::proxy::{CHUNK_FRAMES, ProxySize};
use crate::proxy_process::{self, Files, FrameOutput, Limits, Permit};
use std::path::Path;
use std::process::Command;
use std::sync::{Mutex, atomic::AtomicBool};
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

    pub fn finish(&mut self) -> Result<(), String> {
        self.output.finish(self.timeout)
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
}
