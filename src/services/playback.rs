//! Playback timing, decoder supervision, and original-source audio.
//!
//! Workers deliver raw frames and notify their caller through a callback; this
//! service has no dependency on the desktop UI or texture lifecycle.

use folder::preferences::AccelerationMode;
use folder::proxy::{CHUNK_FRAMES, PROXY_FPS, ProxyCache, ProxyChunk, ProxySize};
use folder::video_decode::VideoDecoder;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub(crate) struct PlaybackState {
    pub(crate) control: Arc<PlaybackControl>,
    pub(crate) receiver: Receiver<PlaybackEvent>,
}

#[derive(Default)]
pub(crate) struct PlaybackControl {
    pub(crate) stop: AtomicBool,
    pub(crate) paused: Mutex<bool>,
    pub(crate) wake: Condvar,
    pub(crate) process: Mutex<Option<std::process::Child>>,
    pub(crate) encoder: Mutex<Option<std::process::Child>>,
    pub(crate) audio: Mutex<Option<std::process::Child>>,
}

impl PlaybackControl {
    pub(crate) fn pause(&self) {
        if let Ok(mut paused) = self.paused.lock() {
            *paused = true;
        }
        self.wake.notify_all();
        self.stop_audio();
    }

    pub(crate) fn resume(&self) {
        if let Ok(mut paused) = self.paused.lock() {
            *paused = false;
        }
        self.wake.notify_all();
    }

    pub(crate) fn stop(&self) {
        {
            // Use the same mutex as both paused waits so stop cannot notify in
            // between their predicate check and registration on the condvar.
            // Poisoning must not prevent cancellation or child cleanup.
            let _paused = self
                .paused
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            self.stop.store(true, Ordering::Relaxed);
            self.wake.notify_all();
        }
        for slot in [&self.process, &self.encoder] {
            // The stop flag is durable; workers observe it before spawning and
            // while supervising a child. Never block the GUI on their slots.
            if let Ok(mut process) = slot.try_lock() {
                if let Some(child) = process.as_mut() {
                    let _ = child.kill();
                }
            }
        }
        self.stop_audio();
    }

    pub(crate) fn wait_until_playing(&self) -> bool {
        let Ok(mut paused) = self.paused.lock() else {
            return false;
        };
        while *paused && !self.stop.load(Ordering::Relaxed) {
            let Ok(guard) = self.wake.wait(paused) else {
                return false;
            };
            paused = guard;
        }
        !self.stop.load(Ordering::Relaxed)
    }

    pub(crate) fn stop_audio(&self) {
        if let Ok(mut audio) = self.audio.lock() {
            if let Some(mut child) = audio.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

pub(crate) struct PlaybackFrame {
    pub(crate) rgba: Vec<u8>,
    pub(crate) seconds: f64,
    pub(crate) size: ProxySize,
}

pub(crate) enum PlaybackEvent {
    Frame(PlaybackFrame),
    Error(String),
    Warning(String),
}

pub(crate) fn seek_frame(seconds: f64) -> Result<(u64, u64), String> {
    if !seconds.is_finite() || seconds < 0.0 || seconds > u32::MAX as f64 {
        return Err("预览时间无效".into());
    }
    let frame = (seconds * PROXY_FPS - 1e-7).ceil().max(0.0) as u64;
    Ok((frame / CHUNK_FRAMES, frame % CHUNK_FRAMES))
}

pub(crate) fn stepped_preview_seconds(seconds: f64, duration: f64, forward: bool) -> Option<f64> {
    if !seconds.is_finite()
        || !duration.is_finite()
        || duration <= 0.0
        || duration > u32::MAX as f64
    {
        return None;
    }
    // Still previews round upward to a proxy frame and clamp at the final
    // frame. Step from that displayed frame, including after arbitrary seeks.
    let last = ((duration * PROXY_FPS - 1e-7).ceil() - 1.0).max(0.0) as u64;
    let current = ((seconds.max(0.0) * PROXY_FPS - 1e-7).ceil().max(0.0) as u64).min(last);
    let next = if forward {
        current.saturating_add(1).min(last)
    } else {
        current.saturating_sub(1)
    };
    Some(next as f64 / PROXY_FPS)
}

pub(crate) fn finish_process(
    slot: &Mutex<Option<std::process::Child>>,
    kill: bool,
) -> Result<(), String> {
    let child = slot.lock().map_err(|_| "播放进程锁不可用")?.take();
    if let Some(mut child) = child {
        if kill {
            let _ = child.kill();
        }
        let status = child
            .wait()
            .map_err(|error| format!("无法回收播放进程：{error}"))?;
        if !kill && !status.success() {
            return Err(format!("代理解码失败：{status}"));
        }
    }
    Ok(())
}

fn spawn_cached_decoder(
    chunk: &ProxyChunk,
    control: &PlaybackControl,
    decoder: VideoDecoder,
) -> Result<std::process::ChildStdout, String> {
    if control.stop.load(Ordering::Relaxed) {
        return Err("播放已取消".into());
    }
    let executable = folder::media_tools::executable("ffmpeg");
    let mut command = std::process::Command::new(executable);
    decoder.append_args(&mut command);
    let mut child = command
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-threads",
            "2",
            "-i",
        ])
        .arg(&chunk.path)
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
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|error| format!("无法启动代理解码：{error}"))?;
    let stdout = child.stdout.take().ok_or("无法读取代理帧")?;
    let mut slot = control.process.lock().map_err(|_| "播放进程锁不可用")?;
    if control.stop.load(Ordering::Relaxed) {
        let _ = child.kill();
        let _ = child.wait();
        return Err("播放已取消".into());
    }
    *slot = Some(child);
    Ok(stdout)
}

/// Restart a failed hardware decoder at the beginning of this bounded chunk,
/// discard already delivered frames, then continue at the same timestamp.
/// Never replay frames or start fallback after cancellation.
pub(crate) struct CachedDecoder<'a> {
    chunk: &'a ProxyChunk,
    control: &'a PlaybackControl,
    stdout: Option<std::process::ChildStdout>,
    decoder: VideoDecoder,
    frames_read: u64,
}

impl<'a> CachedDecoder<'a> {
    pub(crate) fn new(
        chunk: &'a ProxyChunk,
        control: &'a PlaybackControl,
        mode: AccelerationMode,
    ) -> Result<Self, String> {
        let decoder = VideoDecoder::candidates(mode)[0];
        Ok(Self {
            chunk,
            control,
            stdout: Some(spawn_cached_decoder(chunk, control, decoder)?),
            decoder,
            frames_read: 0,
        })
    }

    pub(crate) fn read_frame(&mut self, rgba: &mut [u8]) -> Result<(), String> {
        if self.control.stop.load(Ordering::Relaxed) {
            return Err("播放已取消".into());
        }
        if let Err(error) = self
            .stdout
            .as_mut()
            .ok_or("代理解码器已关闭")?
            .read_exact(rgba)
        {
            if self.control.stop.load(Ordering::Relaxed) {
                return Err("播放已取消".into());
            }
            if !self.decoder.is_hardware() {
                return Err(format!("无法读取代理帧：{error}"));
            }
            self.stdout.take();
            finish_process(&self.control.process, true)?;
            self.decoder = VideoDecoder::Software;
            self.stdout = Some(spawn_cached_decoder(
                self.chunk,
                self.control,
                self.decoder,
            )?);
            for _ in 0..=self.frames_read {
                if self.control.stop.load(Ordering::Relaxed) {
                    return Err("播放已取消".into());
                }
                self.stdout
                    .as_mut()
                    .unwrap()
                    .read_exact(rgba)
                    .map_err(|error| format!("软件解码回退失败：{error}"))?;
            }
        }
        self.frames_read += 1;
        Ok(())
    }
}

impl PlaybackControl {
    pub(crate) fn wait_for_frame(&self, deadline: &mut Instant) -> bool {
        let Ok(mut paused) = self.paused.lock() else {
            return false;
        };
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return false;
            }
            if *paused {
                let Ok(guard) = self.wake.wait(paused) else {
                    return false;
                };
                paused = guard;
                *deadline = Instant::now();
            } else {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return true;
                }
                let Ok((guard, _)) = self.wake.wait_timeout(paused, remaining) else {
                    return false;
                };
                paused = guard;
            }
        }
    }

    pub(crate) fn start_audio(&self, path: &std::path::Path, seconds: f64) -> Result<(), String> {
        let paused = self.paused.lock().map_err(|_| "播放状态不可用")?;
        if *paused || self.stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let mut audio = self.audio.lock().map_err(|_| "音频进程锁不可用")?;
        if audio.is_some() {
            return Ok(());
        }
        let executable = folder::media_tools::executable("ffplay");
        *audio = Some(
            std::process::Command::new(executable)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-nodisp",
                    "-autoexit",
                    "-vn",
                    "-ss",
                ])
                .arg(format!("{seconds:.9}"))
                .arg(path)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|error| format!("音频无法播放：{error}"))?,
        );
        Ok(())
    }
}

pub(crate) fn run_proxy_decoder(
    path: PathBuf,
    offset_seconds: f64,
    has_audio: bool,
    proxy_size: ProxySize,
    control: Arc<PlaybackControl>,
    sender: SyncSender<PlaybackEvent>,
    repaint: impl Fn() + Send + 'static,
    cache: Arc<ProxyCache>,
) {
    let mut prefetch: Option<thread::JoinHandle<Result<Option<ProxyChunk>, String>>> = None;
    let result = (|| -> Result<(), String> {
        let (mut index, mut skip) = seek_frame(offset_seconds)?;
        let frame_interval = Duration::from_secs_f64(1.0 / PROXY_FPS);
        let mut audio_enabled = has_audio;
        let mut deadline = Instant::now();
        loop {
            if !control.wait_until_playing() {
                return Ok(());
            }
            let chunk = if let Some(worker) = prefetch.take() {
                if !worker.is_finished() {
                    control.stop_audio();
                }
                worker.join().map_err(|_| "代理生成线程异常退出")??
            } else {
                cache.ensure_chunk(&path, index, proxy_size, &control.stop, &control.encoder)?
            };
            let Some(chunk) = chunk else {
                return Ok(());
            };
            if !control.wait_until_playing() {
                return Ok(());
            }
            // The next chunk is the only speculative work, even for very long clips.
            let full_chunk = chunk.frame_count == CHUNK_FRAMES;
            if full_chunk {
                let cache = Arc::clone(&cache);
                let control = Arc::clone(&control);
                let path = path.clone();
                prefetch = Some(thread::spawn(move || {
                    if !control.wait_until_playing() {
                        return Ok(None);
                    }
                    cache.ensure_chunk(
                        &path,
                        index + 1,
                        proxy_size,
                        &control.stop,
                        &control.encoder,
                    )
                }));
            }
            let mut decoder =
                CachedDecoder::new(&chunk, &control, cache.video_preferences().decode)?;
            for frame_index in 0..chunk.frame_count {
                if control.stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let mut rgba = vec![0; proxy_size.width * proxy_size.height * 4];
                decoder.read_frame(&mut rgba)?;
                if frame_index < skip {
                    continue;
                }
                // A cold chunk or a slow decoder can stall. Rebase video and audio together.
                if Instant::now().saturating_duration_since(deadline) > frame_interval {
                    control.stop_audio();
                    deadline = Instant::now();
                }
                if !control.wait_for_frame(&mut deadline) {
                    return Ok(());
                }
                let seconds = chunk.start_seconds + frame_index as f64 / PROXY_FPS;
                match sender.try_send(PlaybackEvent::Frame(PlaybackFrame {
                    rgba,
                    seconds,
                    size: proxy_size,
                })) {
                    Ok(()) => {
                        if audio_enabled {
                            if let Err(error) = control.start_audio(&path, seconds) {
                                audio_enabled = false;
                                let _ = sender.try_send(PlaybackEvent::Warning(error));
                            }
                        }
                        repaint();
                    }
                    Err(mpsc::TrySendError::Full(_)) => {}
                    Err(mpsc::TrySendError::Disconnected(_)) => return Ok(()),
                }
                deadline += frame_interval;
            }
            drop(decoder);
            finish_process(&control.process, false)?;
            if !full_chunk {
                return Ok(());
            }
            index += 1;
            skip = 0;
        }
    })();
    let cancelled = control.stop.load(Ordering::Relaxed);
    control.stop();
    let _ = finish_process(&control.process, true);
    if let Some(worker) = prefetch {
        let _ = worker.join();
    }
    let _ = finish_process(&control.encoder, true);
    if let Err(error) = result {
        if !cancelled {
            let _ = sender.try_send(PlaybackEvent::Error(error));
            repaint();
        }
    }
}
