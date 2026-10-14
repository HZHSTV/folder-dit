//! Hardware-first proxy encoder selection. Call only from encoding workers.
//!
//! A listed encoder is only a candidate: its driver may be unavailable or busy.
//! The caller must retry a failed hardware encode with the next candidate and
//! call `mark_failed` only for an actual failure, never for cancellation.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const PROBE_OUTPUT_LIMIT: usize = 256 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(20);
type ProbeMap = HashMap<OsString, Arc<Mutex<ProbeState>>>;
static PROBES: OnceLock<Mutex<ProbeMap>> = OnceLock::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProxyEncoder {
    VideoToolbox,
    Nvenc,
    Qsv,
    Amf,
    Software,
}

impl ProxyEncoder {
    pub fn name(self) -> &'static str {
        match self {
            Self::VideoToolbox => "h264_videotoolbox",
            Self::Nvenc => "h264_nvenc",
            Self::Qsv => "h264_qsv",
            Self::Amf => "h264_amf",
            Self::Software => "libx264",
        }
    }

    pub fn is_hardware(self) -> bool {
        self != Self::Software
    }

    /// Add codec/quality/rate options. The caller adds pixel format, frame rate,
    /// GOP size, `-bf 0`, and the common MPEG-TS output options.
    pub fn append_args(
        self,
        command: &mut Command,
        crf: u8,
        max_rate_kbps: u32,
        buffer_kbits: u32,
    ) {
        command.args(["-c:v", self.name()]);
        match self {
            Self::VideoToolbox => {
                // Never hide hardware failure behind VideoToolbox software mode.
                command.args(["-allow_sw", "0", "-realtime", "1"]);
            }
            Self::Nvenc => {
                command.args(["-preset", "p1", "-tune", "ll", "-rc", "vbr"]);
            }
            Self::Qsv => {
                command.args(["-preset", "veryfast"]);
            }
            Self::Amf => {
                command.args([
                    "-usage",
                    "transcoding",
                    "-quality",
                    "speed",
                    "-rc",
                    "vbr_peak",
                ]);
            }
            Self::Software => {
                command.args(["-preset", "ultrafast", "-crf"]);
                command.arg(crf.to_string());
            }
        }
        if self.is_hardware() {
            command.arg("-b:v").arg(format!("{max_rate_kbps}k"));
        }
        command.arg("-maxrate").arg(format!("{max_rate_kbps}k"));
        command.arg("-bufsize").arg(format!("{buffer_kbits}k"));
    }
}

#[derive(Default)]
struct ProbeState {
    available: Option<HashSet<ProxyEncoder>>,
    failed: HashSet<ProxyEncoder>,
}

fn state_for(executable: &OsStr) -> Result<Arc<Mutex<ProbeState>>, String> {
    let mut probes = PROBES
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| "代理编码器缓存锁不可用")?;
    Ok(Arc::clone(probes.entry(executable.to_owned()).or_default()))
}

/// Probe the executable once per app session, then return hardware candidates
/// followed by software. A failed/unsupported capability probe falls back to
/// software; cancellation returns an error without caching an unavailable GPU.
pub fn candidates(
    executable: &OsStr,
    cancelled: &AtomicBool,
    process: &Mutex<Option<Child>>,
) -> Result<Vec<ProxyEncoder>, String> {
    let state = state_for(executable)?;
    let mut state = loop {
        check_cancelled(cancelled)?;
        match state.try_lock() {
            Ok(guard) => break guard,
            Err(std::sync::TryLockError::WouldBlock) => thread::sleep(POLL_INTERVAL),
            Err(_) => return Err("代理编码器探测锁不可用".into()),
        }
    };
    if state.available.is_none() {
        state.available = Some(
            probe_encoders(executable, cancelled, process, PROBE_TIMEOUT)?
                .as_deref()
                .map(parse_encoders)
                .unwrap_or_default(),
        );
    }
    check_cancelled(cancelled)?;
    Ok(ordered_candidates(
        platform_hardware(),
        state.available.as_ref().unwrap(),
        &state.failed,
    ))
}

/// Disable a hardware candidate for this executable until the app restarts.
/// Do not call this for cancellation or a successful encode.
pub fn mark_failed(executable: &OsStr, encoder: ProxyEncoder) {
    if !encoder.is_hardware() {
        return;
    }
    if let Ok(state) = state_for(executable) {
        if let Ok(mut state) = state.lock() {
            state.failed.insert(encoder);
        }
    }
}

fn platform_hardware() -> &'static [ProxyEncoder] {
    if cfg!(target_os = "macos") {
        &[ProxyEncoder::VideoToolbox]
    } else if cfg!(target_os = "windows") {
        &[ProxyEncoder::Nvenc, ProxyEncoder::Qsv, ProxyEncoder::Amf]
    } else {
        &[]
    }
}

fn ordered_candidates(
    order: &[ProxyEncoder],
    available: &HashSet<ProxyEncoder>,
    failed: &HashSet<ProxyEncoder>,
) -> Vec<ProxyEncoder> {
    order
        .iter()
        .copied()
        .filter(|encoder| available.contains(encoder) && !failed.contains(encoder))
        .chain([ProxyEncoder::Software])
        .collect()
}

fn parse_encoders(output: &[u8]) -> HashSet<ProxyEncoder> {
    let names: HashSet<_> = String::from_utf8_lossy(output)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let flags = fields.next()?;
            (flags.len() == 6 && flags.starts_with('V'))
                .then(|| fields.next().map(str::to_owned))
                .flatten()
        })
        .collect();
    [
        ProxyEncoder::VideoToolbox,
        ProxyEncoder::Nvenc,
        ProxyEncoder::Qsv,
        ProxyEncoder::Amf,
    ]
    .into_iter()
    .filter(|encoder| names.contains(encoder.name()))
    .collect()
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Relaxed) {
        Err("代理编码器探测已取消".into())
    } else {
        Ok(())
    }
}

struct ProbeChild<'a> {
    process: &'a Mutex<Option<Child>>,
    id: u32,
}

impl Drop for ProbeChild<'_> {
    fn drop(&mut self) {
        let mut slot = self
            .process
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if slot.as_ref().is_some_and(|child| child.id() == self.id) {
            if let Some(mut child) = slot.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

fn probe_encoders(
    executable: &OsStr,
    cancelled: &AtomicBool,
    process: &Mutex<Option<Child>>,
    timeout: Duration,
) -> Result<Option<Vec<u8>>, String> {
    let mut slot = process.lock().map_err(|_| "代理编码器进程锁不可用")?;
    check_cancelled(cancelled)?;
    if slot.is_some() {
        return Err("代理编码进程仍在运行".into());
    }
    let Ok(mut child) = Command::new(executable)
        .args(["-hide_banner", "-encoders"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return Ok(None);
    };
    let stdout = child.stdout.take().expect("piped encoder listing");
    let owner = ProbeChild {
        process,
        id: child.id(),
    };
    *slot = Some(child);
    drop(slot);
    // Limit memory and close the pipe on oversized output. stderr is discarded,
    // so neither stream can fill its pipe and deadlock the FFmpeg child.
    let (sender, receiver) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut output = Vec::new();
        let result = stdout
            .take(PROBE_OUTPUT_LIMIT as u64 + 1)
            .read_to_end(&mut output)
            .ok()
            .filter(|_| output.len() <= PROBE_OUTPUT_LIMIT)
            .map(|_| output);
        let _ = sender.send(result);
    });
    let deadline = Instant::now() + timeout;
    let success = loop {
        check_cancelled(cancelled)?;
        let status = {
            let mut slot = process.lock().map_err(|_| "代理编码器进程锁不可用")?;
            slot.as_mut()
                .filter(|child| child.id() == owner.id)
                .ok_or("代理编码器探测进程已移除")?
                .try_wait()
        };
        match status {
            Ok(Some(status)) => break status.success(),
            Err(_) => break false,
            Ok(None) if Instant::now() >= deadline => break false,
            Ok(None) => thread::sleep(POLL_INTERVAL),
        }
    };
    drop(owner);
    check_cancelled(cancelled)?;
    // Do not wait indefinitely if a custom executable leaves a descendant
    // holding stdout open after its own exit. Normal FFmpeg closes it on exit.
    Ok(success
        .then(|| {
            receiver
                .recv_timeout(Duration::from_millis(100))
                .ok()
                .flatten()
        })
        .flatten())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LISTING: &[u8] = b"Encoders:\n V....D h264_videotoolbox hardware\n V....D h264_nvenc NVIDIA\n V..... h264_qsv Intel\n V....D h264_amf AMD\n V....D libx264 software\n A..... aac audio\n";

    #[test]
    fn hardware_order_and_failed_candidates_preserve_software_fallback() {
        let available = parse_encoders(LISTING);
        let windows = [ProxyEncoder::Nvenc, ProxyEncoder::Qsv, ProxyEncoder::Amf];
        let failed = HashSet::from([ProxyEncoder::Nvenc]);
        assert_eq!(
            ordered_candidates(&windows, &available, &failed),
            [ProxyEncoder::Qsv, ProxyEncoder::Amf, ProxyEncoder::Software]
        );
        assert_eq!(
            ordered_candidates(&[ProxyEncoder::VideoToolbox], &available, &failed),
            [ProxyEncoder::VideoToolbox, ProxyEncoder::Software]
        );
        assert_eq!(
            ordered_candidates(&windows, &HashSet::new(), &failed),
            [ProxyEncoder::Software]
        );
        assert!(parse_encoders(b"h264_nvenc is mentioned but not an encoder row").is_empty());
    }

    #[test]
    fn every_hardware_backend_uses_bitrate_limits_without_software_crf() {
        for encoder in [
            ProxyEncoder::VideoToolbox,
            ProxyEncoder::Nvenc,
            ProxyEncoder::Qsv,
            ProxyEncoder::Amf,
        ] {
            let mut command = Command::new("ffmpeg");
            encoder.append_args(&mut command, 32, 500, 1000);
            let args: Vec<_> = command
                .get_args()
                .map(|arg| arg.to_str().unwrap())
                .collect();
            for pair in [
                ["-c:v", encoder.name()],
                ["-b:v", "500k"],
                ["-maxrate", "500k"],
                ["-bufsize", "1000k"],
            ] {
                assert!(args.windows(2).any(|window| window == pair), "{args:?}");
            }
            assert!(!args.contains(&"-crf"));
            if encoder == ProxyEncoder::VideoToolbox {
                assert!(args.windows(2).any(|window| window == ["-allow_sw", "0"]));
            }
        }
    }

    #[test]
    fn software_retains_crf_ultrafast_and_shared_rate_limits() {
        let mut command = Command::new("ffmpeg");
        ProxyEncoder::Software.append_args(&mut command, 32, 500, 1000);
        let args: Vec<_> = command
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect();
        assert_eq!(
            args,
            [
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-crf",
                "32",
                "-maxrate",
                "500k",
                "-bufsize",
                "1000k"
            ]
        );
    }

    #[cfg(unix)]
    mod process_tests {
        use super::*;
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        use std::path::PathBuf;
        use std::sync::atomic::AtomicU64;

        static SEQUENCE: AtomicU64 = AtomicU64::new(0);

        struct Fixture(PathBuf);

        impl Fixture {
            fn new(body: &str) -> Self {
                let path = std::env::temp_dir().join(format!(
                    "folder-encoder-probe-{}-{}",
                    std::process::id(),
                    SEQUENCE.fetch_add(1, Ordering::Relaxed)
                ));
                let fixture = Self(path);
                fixture.write(body);
                fixture
            }

            fn write(&self, body: &str) {
                fs::write(&self.0, format!("#!/bin/sh\n{body}\n")).unwrap();
                fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700)).unwrap();
            }
        }

        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_file(&self.0);
            }
        }

        #[test]
        fn probe_result_is_cached_and_only_failed_hardware_is_disabled() {
            let fixture = Fixture::new(
                "printf ' V....D h264_videotoolbox hardware\\n V....D h264_nvenc hardware\\n'",
            );
            let cancelled = AtomicBool::new(false);
            let process = Mutex::new(None);
            let first = candidates(fixture.0.as_os_str(), &cancelled, &process).unwrap();
            fixture.write("exit 1");
            assert_eq!(
                candidates(fixture.0.as_os_str(), &cancelled, &process).unwrap(),
                first
            );
            for encoder in first
                .iter()
                .copied()
                .filter(|encoder| encoder.is_hardware())
            {
                mark_failed(fixture.0.as_os_str(), encoder);
            }
            mark_failed(fixture.0.as_os_str(), ProxyEncoder::Software);
            assert_eq!(
                candidates(fixture.0.as_os_str(), &cancelled, &process).unwrap(),
                [ProxyEncoder::Software]
            );
            assert!(process.lock().unwrap().is_none());
        }

        #[test]
        fn cancelled_probe_reaps_process_and_can_be_retried() {
            let fixture = Fixture::new("exec sleep 10");
            let cancelled = Arc::new(AtomicBool::new(false));
            let process = Arc::new(Mutex::new(None));
            let path = fixture.0.clone();
            let worker_cancel = Arc::clone(&cancelled);
            let worker_process = Arc::clone(&process);
            let worker = thread::spawn(move || {
                candidates(path.as_os_str(), &worker_cancel, &worker_process)
            });
            let deadline = Instant::now() + Duration::from_secs(2);
            while process.lock().unwrap().is_none() {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            }
            cancelled.store(true, Ordering::Relaxed);
            assert!(worker.join().unwrap().is_err());
            assert!(process.lock().unwrap().is_none());
            assert!(
                state_for(fixture.0.as_os_str())
                    .unwrap()
                    .lock()
                    .unwrap()
                    .available
                    .is_none()
            );
            fixture.write("printf ' V....D h264_videotoolbox hardware\\n'");
            cancelled.store(false, Ordering::Relaxed);
            assert!(candidates(fixture.0.as_os_str(), &cancelled, &process).is_ok());
        }

        #[test]
        fn probe_timeout_is_bounded_and_cleans_child_slot() {
            let fixture = Fixture::new("exec sleep 10");
            let process = Mutex::new(None);
            let started = Instant::now();
            assert!(
                probe_encoders(
                    fixture.0.as_os_str(),
                    &AtomicBool::new(false),
                    &process,
                    Duration::from_millis(60)
                )
                .unwrap()
                .is_none()
            );
            assert!(started.elapsed() < Duration::from_secs(2));
            assert!(process.lock().unwrap().is_none());
        }

        #[test]
        fn oversized_probe_output_is_rejected_without_a_pipe_deadlock() {
            let fixture = Fixture::new("exec head -c 300000 /dev/zero");
            let process = Mutex::new(None);
            let started = Instant::now();
            assert!(
                probe_encoders(
                    fixture.0.as_os_str(),
                    &AtomicBool::new(false),
                    &process,
                    Duration::from_secs(1),
                )
                .unwrap()
                .is_none()
            );
            assert!(started.elapsed() < Duration::from_secs(2));
            assert!(process.lock().unwrap().is_none());
        }

        #[test]
        fn cancellation_does_not_wait_for_another_workers_probe_lock() {
            let fixture = Fixture::new("exit 0");
            let state = state_for(fixture.0.as_os_str()).unwrap();
            let _guard = state.lock().unwrap();
            let cancelled = Arc::new(AtomicBool::new(false));
            let worker_cancel = Arc::clone(&cancelled);
            let path = fixture.0.clone();
            let (sender, receiver) = mpsc::sync_channel(1);
            let worker = thread::spawn(move || {
                let result = candidates(path.as_os_str(), &worker_cancel, &Mutex::new(None));
                sender.send(result).unwrap();
            });
            thread::sleep(POLL_INTERVAL * 2);
            cancelled.store(true, Ordering::Relaxed);
            assert!(
                receiver
                    .recv_timeout(Duration::from_secs(2))
                    .unwrap()
                    .is_err()
            );
            worker.join().unwrap();
        }
    }
}
