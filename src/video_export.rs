//! Accurate local range export. Video is reencoded as H.264 (software CRF 18 or
//! hardware-specific quality) and the first audio stream, when present, as AAC.
//! Boundaries have source-frame/audio-packet
//! precision; this is not a lossless stream-copy operation.

use crate::MediaMetadata;
use crate::preferences::{AccelerationMode, VideoPreferences};
use crate::proxy_encoder::{self, ProxyEncoder};
use crate::proxy_process::{self, Files, Limits, Permit};
use crate::video_decode::VideoDecoder;
use std::fs::{self, Metadata, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Export [start_seconds, end_seconds) to a new MP4 without modifying the source.
/// Both FFprobe and FFmpeg are polled for cancellation and reaped before return.
/// Publication atomically refuses to overwrite: exclusive rename on macOS,
/// or a hard link on other platforms. Unsupported filesystems return an error.
pub fn export_video_range(
    source: &Path,
    destination: &Path,
    start_seconds: f64,
    end_seconds: f64,
    cancel: &AtomicBool,
) -> Result<(), String> {
    export_video_range_with_preferences(
        source,
        destination,
        start_seconds,
        end_seconds,
        cancel,
        VideoPreferences {
            decode: AccelerationMode::Software,
            encode: AccelerationMode::Software,
        },
    )
}

pub fn export_video_range_with_preferences(
    source: &Path,
    destination: &Path,
    start_seconds: f64,
    end_seconds: f64,
    cancel: &AtomicBool,
    video: VideoPreferences,
) -> Result<(), String> {
    check_cancelled(cancel)?;
    if !start_seconds.is_finite()
        || !end_seconds.is_finite()
        || start_seconds < 0.0
        || end_seconds <= start_seconds
    {
        return Err("导出区间必须是有限时间，且满足 0 ≤ 入点 < 出点".into());
    }
    if !destination
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("mp4"))
    {
        return Err("导出文件必须使用 .mp4 扩展名".into());
    }
    let source = source
        .canonicalize()
        .map_err(|error| format!("无法定位源视频：{error}"))?;
    let source_metadata = fs::metadata(&source).map_err(|error| error.to_string())?;
    if !source_metadata.is_file() {
        return Err("导出源必须是普通视频文件".into());
    }
    let filename = destination.file_name().ok_or("导出路径缺少文件名")?;
    let parent = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .canonicalize()
        .map_err(|error| format!("无法访问导出目录：{error}"))?;
    if !parent.is_dir() {
        return Err("导出位置不是目录".into());
    }
    let destination = parent.join(filename);
    if destination == source {
        return Err("导出文件不能覆盖源视频".into());
    }
    ensure_absent(&destination)?;
    let metadata = probe_cancellable(&source, cancel)?;
    if metadata.video_codec.is_none() {
        return Err("所选源文件没有可导出的视频流".into());
    }
    let duration = metadata
        .duration_seconds
        .filter(|duration| duration.is_finite() && *duration > 0.0)
        .ok_or("无法确定源视频时长，不能导出指定区间")?;
    if end_seconds > duration {
        return Err(format!("出点超过源视频时长（{duration:.3} 秒）"));
    }
    check_cancelled(cancel)?;
    let temporary = TemporaryOutput::create(&parent)?;
    encode_range(
        &source,
        &temporary.0,
        start_seconds,
        end_seconds,
        cancel,
        video,
    )?;
    check_cancelled(cancel)?;
    let final_source_metadata =
        fs::metadata(&source).map_err(|error| format!("导出后无法检查源视频：{error}"))?;
    if !same_source(&source_metadata, &final_source_metadata) {
        return Err("源视频在导出过程中发生变化，未发布导出文件".into());
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(&temporary.0)
        .and_then(|file| file.sync_all())
        .map_err(|error| format!("无法同步导出文件：{error}"))?;
    check_cancelled(cancel)?;
    crate::file_ops::publish_file_without_overwrite(&temporary.0, &destination)
        .map_err(|error| format!("无法发布导出文件（目标必须不存在）：{error}"))?;
    Ok(())
}

fn encode_range(
    source: &Path,
    destination: &Path,
    start_seconds: f64,
    end_seconds: f64,
    cancel: &AtomicBool,
    video: VideoPreferences,
) -> Result<(), String> {
    let executable = crate::media_tools::executable("ffmpeg");
    let process = Mutex::new(None);
    let mut hardware_busy = false;
    let mut last_error = "没有可用的视频编码器".to_string();
    for encoder in proxy_encoder::candidates_for_mode(&executable, cancel, &process, video.encode)?
    {
        for &decoder in VideoDecoder::candidates(video.decode) {
            check_cancelled(cancel)?;
            let hardware = encoder.is_hardware() || decoder.is_hardware();
            if hardware && hardware_busy {
                continue;
            }
            let Some(permit) = Permit::acquire(cancel, hardware)? else {
                hardware_busy = true;
                continue;
            };
            if encoder.is_hardware() && proxy_encoder::has_failed(&executable, encoder) {
                continue;
            }
            let files = Files::new(destination)?;
            let mut command = crate::media_tools::command(&executable);
            decoder.append_args(&mut command);
            // Accurate input seeking decodes and discards the span from the preceding
            // keyframe to the requested time when transcoding (FFmpeg -ss documentation).
            command
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-nostdin",
                    "-y",
                    "-ss",
                ])
                .arg(format!("{start_seconds:.9}"))
                .args(["-accurate_seek", "-i"])
                .arg(source)
                .arg("-t")
                .arg(format!("{:.9}", end_seconds - start_seconds))
                .args([
                    "-map",
                    "0:v:0",
                    "-map",
                    "0:a:0?",
                    "-sn",
                    "-dn",
                    "-map_chapters",
                    "-1",
                    "-vf",
                    "pad=ceil(iw/2)*2:ceil(ih/2)*2",
                ]);
            encoder.append_export_args(&mut command);
            command
                .args([
                    "-threads",
                    "2",
                    "-pix_fmt",
                    "yuv420p",
                    "-fps_mode",
                    "vfr",
                    "-c:a",
                    "aac",
                    "-b:a",
                    "192k",
                    "-movflags",
                    "+faststart",
                    "-abort_on",
                    "empty_output_stream",
                    "-progress",
                    "pipe:1",
                    "-nostats",
                    "-f",
                    "mp4",
                ])
                .arg(&files.output);
            let quarantine = || {
                if !decoder.is_hardware() {
                    proxy_encoder::mark_failed(&executable, encoder);
                }
            };
            let result = (|| {
                let completed = proxy_process::run(
                    command,
                    files,
                    permit,
                    cancel,
                    &process,
                    Limits {
                        wall: Duration::from_secs_f64(
                            ((end_seconds - start_seconds) * 30.0 + 60.0).clamp(180.0, 86400.0),
                        ),
                        // Whole-file MP4 faststart relocation can spend substantial
                        // time on I/O after frame/time progress stops. Keep export
                        // bounded by its wall deadline and cancellation instead.
                        stalled: None,
                        stdout_bytes: 64 * 1024 * 1024,
                    },
                    quarantine,
                )?;
                check_cancelled(cancel)?;
                let valid = (|| {
                    if !completed.status.success() {
                        return Err(format!(
                            "视频区间导出失败：{}",
                            String::from_utf8_lossy(&completed.stderr).trim()
                        ));
                    }
                    let exported = probe_cancellable(&completed.files.output, cancel)?;
                    if exported.video_codec.as_deref() != Some("h264")
                        || !exported
                            .duration_seconds
                            .is_some_and(|seconds| seconds.is_finite() && seconds > 0.0)
                    {
                        return Err("导出结果没有有效的 H.264 视频内容".into());
                    }
                    check_cancelled(cancel)?;
                    // Keep hardware ownership through output validation.
                    fs::rename(&completed.files.output, destination)
                        .map_err(|error| format!("无法暂存导出文件：{error}"))
                })();
                if valid.is_err() && !cancel.load(Ordering::Relaxed) {
                    quarantine();
                }
                valid
            })();
            match result {
                Ok(()) => return Ok(()),
                Err(error) => {
                    check_cancelled(cancel)?;
                    last_error = error;
                    if !decoder.is_hardware() && encoder == ProxyEncoder::Software {
                        return Err(last_error);
                    }
                }
            }
        }
    }
    Err(last_error)
}

fn ensure_absent(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err("导出目标已存在，请选择新的文件名".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("无法检查导出目标：{error}")),
    }
}

fn same_source(before: &Metadata, after: &Metadata) -> bool {
    if !after.is_file()
        || before.len() != after.len()
        || before.modified().ok() != after.modified().ok()
    {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if before.dev() != after.dev() || before.ino() != after.ino() {
            return false;
        }
    }
    true
}

struct TemporaryOutput(PathBuf);

impl TemporaryOutput {
    fn create(parent: &Path) -> Result<Self, String> {
        for _ in 0..8 {
            let path = parent.join(format!(
                ".folder-dit-export-{}-{}-{}.tmp.mp4",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos(),
                NEXT_TEMP.fetch_add(1, Ordering::Relaxed),
            ));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(format!("无法创建临时导出文件：{error}")),
            }
        }
        Err("无法分配唯一的临时导出文件".into())
    }
}

impl Drop for TemporaryOutput {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn check_cancelled(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        Err("视频区间导出已取消".into())
    } else {
        Ok(())
    }
}

fn probe_cancellable(path: &Path, cancel: &AtomicBool) -> Result<MediaMetadata, String> {
    let executable = crate::media_tools::executable("ffprobe");
    let mut command = crate::media_tools::command(executable);
    command
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration:format_tags=creation_time:stream=codec_type,codec_name,width,height",
            "-of",
            "default=noprint_wrappers=1:nokey=0",
        ])
        .arg(path);
    let output = run_cancellable(&mut command, cancel)?;
    if !output.status.success() {
        return Err(process_error("无法读取视频信息", &output));
    }
    crate::parse_probe_output(&String::from_utf8_lossy(&output.stdout))
        .map_err(|error| error.to_string())
}

fn process_error(prefix: &str, output: &Output) -> String {
    let detail = String::from_utf8_lossy(&output.stderr);
    format!("{prefix}（{}）：{}", output.status, detail.trim())
}

fn read_bounded(mut reader: impl Read, limit: usize) -> std::io::Result<Vec<u8>> {
    let mut captured = Vec::new();
    let mut buffer = [0_u8; 4096];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            return Ok(captured);
        }
        let keep = count.min(limit.saturating_sub(captured.len()));
        captured.extend_from_slice(&buffer[..keep]);
    }
}

fn run_cancellable(command: &mut Command, cancel: &AtomicBool) -> Result<Output, String> {
    check_cancelled(cancel)?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("无法启动视频处理程序：{error}"))?;
    let stdout = child.stdout.take().expect("piped child stdout");
    let stderr = child.stderr.take().expect("piped child stderr");
    let stdout = thread::spawn(move || read_bounded(stdout, 65_536));
    let stderr = thread::spawn(move || read_bounded(stderr, 32_768));
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            break Err("视频区间导出已取消".to_string());
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!("无法等待视频处理程序：{error}"));
            }
        }
    };
    let stdout = stdout
        .join()
        .map_err(|_| "无法读取视频处理输出".to_string());
    let stderr = stderr
        .join()
        .map_err(|_| "无法读取视频处理错误输出".to_string());
    let status = status?;
    check_cancelled(cancel)?;
    Ok(Output {
        status,
        stdout: stdout?.map_err(|error| error.to_string())?,
        stderr: stderr?.map_err(|error| error.to_string())?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::Arc;
    use std::time::Instant;

    #[test]
    fn hardware_preferences_export_valid_h264_and_preserve_source_and_destination() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let source = fs::read(fixture.source()).unwrap();
        let output = fixture.0.join("hardware.mp4");
        let video = VideoPreferences {
            decode: AccelerationMode::Hardware,
            encode: AccelerationMode::Hardware,
        };
        export_video_range_with_preferences(
            &fixture.source(),
            &output,
            0.5,
            2.0,
            &AtomicBool::new(false),
            video,
        )
        .unwrap();
        let metadata = probe_cancellable(&output, &AtomicBool::new(false)).unwrap();
        assert_eq!(metadata.video_codec.as_deref(), Some("h264"));
        assert!((metadata.duration_seconds.unwrap() - 1.5).abs() < 0.15);
        assert!(metadata.has_audio);
        let bytes = fs::read(&output).unwrap();
        assert!(
            export_video_range_with_preferences(
                &fixture.source(),
                &output,
                0.5,
                2.0,
                &AtomicBool::new(false),
                video
            )
            .is_err()
        );
        assert_eq!(fs::read(&output).unwrap(), bytes);
        assert_eq!(fs::read(fixture.source()).unwrap(), source);
        fixture.assert_no_temporary_files();
    }

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Option<Self> {
            for (variable, fallback) in [("FOLDER_FFMPEG", "ffmpeg"), ("FOLDER_FFPROBE", "ffprobe")]
            {
                let executable = std::env::var_os(variable).unwrap_or_else(|| fallback.into());
                if !Command::new(executable)
                    .arg("-version")
                    .output()
                    .is_ok_and(|output| output.status.success())
                {
                    eprintln!("{fallback} unavailable; skipping video-export integration test");
                    return None;
                }
            }
            let fixture = Self::empty();
            let output = Command::new(ffmpeg()).args([
                "-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=red:s=160x90:r=24:d=3",
                "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=3", "-vf",
                "drawbox=c=blue:t=fill:enable='gte(t,1)',drawbox=c=green:t=fill:enable='gte(t,2)'",
                "-c:v", "libx264", "-preset", "ultrafast", "-g", "72", "-keyint_min", "72", "-sc_threshold", "0",
                "-threads", "2", "-pix_fmt", "yuv420p", "-c:a", "aac",
            ]).arg(fixture.source()).output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            Some(fixture)
        }

        fn empty() -> Self {
            let root = std::env::temp_dir().join(format!(
                "folder-video-export-test-{}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }

        fn source(&self) -> PathBuf {
            self.0.join("source.mp4")
        }

        fn assert_no_temporary_files(&self) {
            // Cancellation returns after a bounded grace period. A slow child
            // keeps its files until the background reaper confirms its exit.
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let remaining: Vec<_> = fs::read_dir(&self.0)
                    .unwrap()
                    .map(|entry| entry.unwrap().file_name())
                    .filter(|name| {
                        let name = name.to_string_lossy();
                        name.starts_with(".folder-dit-export-")
                            || name.starts_with(".folder-encoder-")
                    })
                    .collect();
                if remaining.is_empty() {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "export cleanup did not remove temporary files: {remaining:?}"
                );
                thread::sleep(Duration::from_millis(10));
            }
        }

        fn long_source(&self) -> PathBuf {
            let path = self.0.join("long.mp4");
            let output = Command::new(ffmpeg())
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=s=640x360:r=60:d=12",
                    "-c:v",
                    "libx264",
                    "-preset",
                    "ultrafast",
                    "-threads",
                    "2",
                    "-pix_fmt",
                    "yuv420p",
                ])
                .arg(&path)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            path
        }

        fn wait_for_active_output(
            &self,
            worker: thread::JoinHandle<Result<(), String>>,
            cancel: &AtomicBool,
        ) -> thread::JoinHandle<Result<(), String>> {
            let started = Instant::now();
            loop {
                if worker.is_finished() {
                    panic!(
                        "export finished before active output was observed: {:?}",
                        worker.join()
                    );
                }
                if fs::read_dir(&self.0)
                    .unwrap()
                    .any(|entry| is_active_output(&entry.unwrap()))
                {
                    return worker;
                }
                if started.elapsed() >= Duration::from_secs(15) {
                    cancel.store(true, Ordering::Relaxed);
                    panic!(
                        "export did not start producing a temporary file: {:?}",
                        worker.join()
                    );
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
    }

    fn is_active_output(entry: &fs::DirEntry) -> bool {
        entry
            .file_name()
            .to_string_lossy()
            .starts_with(".folder-encoder-")
            && entry.path().extension().is_some_and(|value| value == "ts")
            // Windows directory entries cache file length and can remain zero
            // while FFmpeg has its writer open. Query the actual file handle.
            && fs::File::open(entry.path())
                .and_then(|file| file.metadata())
                .is_ok_and(|metadata| metadata.len() > 0)
    }

    #[test]
    fn active_output_detects_growth_while_the_writer_remains_open() {
        let fixture = Fixture::empty();
        let path = fixture.0.join(".folder-encoder-live.ts");
        let mut writer = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        let entry = fs::read_dir(&fixture.0).unwrap().next().unwrap().unwrap();
        assert!(!is_active_output(&entry));
        writer.write_all(b"encoded bytes").unwrap();
        writer.flush().unwrap();
        // Readiness must observe the live file even if this older directory
        // entry still describes the empty file enumerated before the write.
        assert!(is_active_output(&entry));
        drop(writer);
    }

    #[test]
    #[should_panic(
        expected = "export finished before active output was observed: Ok(Err(\"injected encoder admission failure\"))"
    )]
    fn active_output_wait_reports_an_early_worker_error() {
        let fixture = Fixture::empty();
        let cancel = AtomicBool::new(false);
        let worker = thread::spawn(|| Err("injected encoder admission failure".into()));
        let _worker = fixture.wait_for_active_output(worker, &cancel);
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
    fn precise_non_keyframe_range_reencodes_video_audio_and_preserves_source() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let source_bytes = fs::read(fixture.source()).unwrap();
        let source_modified = fs::metadata(fixture.source()).unwrap().modified().unwrap();
        let destination = fixture.0.join("range.mp4");
        export_video_range(
            &fixture.source(),
            &destination,
            1.25,
            2.25,
            &AtomicBool::new(false),
        )
        .unwrap();
        let metadata = crate::probe_media(&destination).unwrap();
        assert_eq!(metadata.video_codec.as_deref(), Some("h264"));
        assert_eq!(metadata.audio_codec.as_deref(), Some("aac"));
        assert!((metadata.duration_seconds.unwrap() - 1.0).abs() <= 1.0 / 24.0 + 0.03);
        let output = Command::new(ffmpeg())
            .args(["-hide_banner", "-loglevel", "error", "-i"])
            .arg(&destination)
            .args(["-an", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .output()
            .unwrap();
        assert!(output.status.success());
        let frame_bytes = 160 * 90 * 3;
        assert_eq!(output.stdout.len() / frame_bytes, 24);
        let first = &output.stdout[..3];
        let last = &output.stdout[23 * frame_bytes..23 * frame_bytes + 3];
        assert!(
            first[2] > 200 && first[0] < 20 && first[1] < 20,
            "{first:?}"
        );
        assert!(last[1] > 90 && last[0] < 20 && last[2] < 20, "{last:?}");
        assert_eq!(fs::read(fixture.source()).unwrap(), source_bytes);
        assert_eq!(
            fs::metadata(fixture.source()).unwrap().modified().unwrap(),
            source_modified
        );
        fixture.assert_no_temporary_files();
    }

    #[test]
    fn rejects_existing_targets_source_aliases_and_invalid_ranges_without_writes() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let destination = fixture.0.join("existing.mp4");
        fs::write(&destination, b"do not overwrite").unwrap();
        let cancel = AtomicBool::new(false);
        assert!(export_video_range(&fixture.source(), &destination, 0.0, 1.0, &cancel).is_err());
        assert_eq!(fs::read(&destination).unwrap(), b"do not overwrite");
        assert!(
            export_video_range(&fixture.source(), &fixture.source(), 0.0, 1.0, &cancel).is_err()
        );
        let alias = fixture.0.join("alias.mp4");
        fs::hard_link(fixture.source(), &alias).unwrap();
        let before = fs::read(&alias).unwrap();
        assert!(export_video_range(&fixture.source(), &alias, 0.0, 1.0, &cancel).is_err());
        assert_eq!(fs::read(alias).unwrap(), before);
        let new = fixture.0.join("new.mp4");
        for (start, end) in [
            (-0.1, 1.0),
            (1.0, 1.0),
            (2.0, 1.0),
            (f64::NAN, 1.0),
            (0.0, f64::INFINITY),
            (0.0, 4.0),
        ] {
            assert!(export_video_range(&fixture.source(), &new, start, end, &cancel).is_err());
            assert!(!new.exists());
        }
        assert!(
            export_video_range(
                &fixture.source(),
                &fixture.0.join("invalid.mov"),
                0.0,
                1.0,
                &cancel
            )
            .is_err()
        );
        fixture.assert_no_temporary_files();
    }

    #[test]
    fn cancellation_before_and_during_encoding_cleans_incomplete_output() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let destination = fixture.0.join("cancelled.mp4");
        let error = export_video_range(
            &fixture.source(),
            &destination,
            0.0,
            1.0,
            &AtomicBool::new(true),
        )
        .unwrap_err();
        assert!(error.contains("取消"));
        let source = fixture.long_source();
        let source_bytes = fs::read(&source).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let worker_destination = destination.clone();
        let worker_source = source.clone();
        let worker = thread::spawn(move || {
            export_video_range(
                &worker_source,
                &worker_destination,
                0.0,
                12.0,
                &worker_cancel,
            )
        });
        let worker = fixture.wait_for_active_output(worker, &cancel);
        cancel.store(true, Ordering::Relaxed);
        let error = worker.join().unwrap().unwrap_err();
        assert!(error.contains("取消"), "{error}");
        assert!(!destination.exists());
        assert_eq!(fs::read(source).unwrap(), source_bytes);
        fixture.assert_no_temporary_files();
    }

    #[test]
    fn destination_created_during_encode_is_never_overwritten() {
        let Some(fixture) = Fixture::new() else {
            return;
        };
        let source = fixture.long_source();
        let destination = fixture.0.join("raced.mp4");
        let worker_destination = destination.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let worker = thread::spawn(move || {
            export_video_range(&source, &worker_destination, 0.0, 12.0, &worker_cancel)
        });
        let worker = fixture.wait_for_active_output(worker, &cancel);
        fs::write(&destination, b"created by another operation").unwrap();
        assert!(worker.join().unwrap().is_err());
        assert_eq!(
            fs::read(destination).unwrap(),
            b"created by another operation"
        );
        fixture.assert_no_temporary_files();
    }
}
