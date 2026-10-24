//! Input-side FFmpeg options. Keep frames in system memory for the existing
//! scale/pad filters and RGBA views; do not request GPU-only output surfaces.
use crate::preferences::AccelerationMode;
use crate::proxy_process::{self, Files, Limits, Permit};
use std::path::Path;
use std::process::Command;
use std::sync::{Mutex, atomic::AtomicBool};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoDecoder {
    D3d11va,
    VideoToolbox,
    Software,
}

/// One bounded thumbnail request, with GPU admission shared with encoders.
pub fn thumbnail(path: &Path, mode: AccelerationMode) -> Result<Vec<u8>, String> {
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
                "scale=112:63:force_original_aspect_ratio=decrease,pad=112:63:(ow-iw)/2:(oh-ih)/2",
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
                stdout_bytes: 112 * 63 * 3,
            },
            || {},
        );
        match result {
            Ok(completed)
                if completed.status.success() && completed.stdout.len() == 112 * 63 * 3 =>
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
