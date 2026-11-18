//! Playback timing, decoder supervision, and original-source audio.
//!
//! Workers deliver raw frames and notify their caller through a callback; this
//! service has no dependency on the desktop UI or texture lifecycle.

use folder::preferences::{AccelerationMode, PlaybackSpeed};
use folder::proxy::{CHUNK_FRAMES, PROXY_FPS, ProxyCache, ProxyChunk, ProxySize};
use folder::video_decode::CachedFrameReader;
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
struct AudioOutput {
    volume: u8,
    child: Option<std::process::Child>,
    // The worker reaps the old player before starting another at its next frame.
    retiring: bool,
}

#[derive(Default)]
pub(crate) struct PlaybackControl {
    pub(crate) stop: AtomicBool,
    /// Published only after normal decoder EOF, never on errors or cancellation.
    pub(crate) completed: AtomicBool,
    pub(crate) paused: Mutex<bool>,
    pub(crate) wake: Condvar,
    decode_clock: Mutex<DecodeClock>,
    pub(crate) process: Mutex<Option<std::process::Child>>,
    pub(crate) encoder: Mutex<Option<std::process::Child>>,
    audio: Mutex<AudioOutput>,
}

impl PlaybackControl {
    pub(crate) fn pause(&self) {
        if let Ok(mut paused) = self.paused.lock() {
            *paused = true;
            self.decode_clock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .pause();
        }
        self.wake.notify_all();
        self.stop_audio();
    }

    pub(crate) fn resume(&self) {
        if let Ok(mut paused) = self.paused.lock() {
            *paused = false;
            self.decode_clock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .resume();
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
            if let Ok(mut process) = slot.try_lock()
                && let Some(child) = process.as_mut()
            {
                let _ = child.kill();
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

    pub(crate) fn set_audio_volume(&self, volume: u8) {
        let mut audio = self.audio.lock().unwrap_or_else(|e| e.into_inner());
        if audio.volume == volume {
            return;
        }
        audio.volume = volume;
        if let Some(child) = &mut audio.child {
            // ffplay accepts a startup volume. Stop only audio, without waiting
            // on the UI thread or interrupting the decoder and its frame clock.
            let _ = child.kill();
            audio.retiring = true;
        }
    }

    pub(crate) fn stop_audio(&self) {
        let mut audio = self.audio.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut child) = audio.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        audio.retiring = false;
    }

    #[cfg(test)]
    pub(crate) fn has_audio_player(&self) -> bool {
        self.audio.lock().unwrap().child.is_some()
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

/// A monotonic decoding clock that stops during every pause, including one
/// requested while the worker is already waiting for a partial frame or exit.
struct DecodeClock {
    origin: Instant,
    paused_since: Option<Instant>,
    paused_total: Duration,
}

impl Default for DecodeClock {
    fn default() -> Self {
        Self {
            origin: Instant::now(),
            paused_since: None,
            paused_total: Duration::ZERO,
        }
    }
}

impl DecodeClock {
    fn pause(&mut self) {
        self.paused_since.get_or_insert_with(Instant::now);
    }

    fn resume(&mut self) {
        if let Some(started) = self.paused_since.take() {
            self.paused_total += started.elapsed();
        }
    }

    fn elapsed(&self) -> Duration {
        self.paused_since
            .unwrap_or_else(Instant::now)
            .saturating_duration_since(self.origin)
            .saturating_sub(self.paused_total)
    }
}

/// The library owns bounded decoder recovery; the playback service supplies
/// its pause-aware clock and keeps the cache lease alive through its caller.
pub(crate) struct CachedDecoder<'a> {
    control: &'a PlaybackControl,
    reader: CachedFrameReader<'a>,
}

impl<'a> CachedDecoder<'a> {
    pub(crate) fn new(
        chunk: &'a ProxyChunk,
        control: &'a PlaybackControl,
        mode: AccelerationMode,
        size: ProxySize,
    ) -> Result<Self, String> {
        Ok(Self {
            control,
            reader: CachedFrameReader::open(
                &chunk.path,
                size,
                chunk.frame_count,
                mode,
                &control.stop,
                &control.process,
            )?,
        })
    }

    pub(crate) fn read_frame(&mut self, rgba: &mut [u8]) -> Result<(), String> {
        let control = self.control;
        self.reader.read_frame(rgba, &|| control.decode_elapsed())
    }

    fn poll(&mut self) -> Result<(), String> {
        let control = self.control;
        self.reader.poll(&|| control.decode_elapsed()).map(|_| ())
    }

    fn finish(&mut self) -> Result<(), String> {
        let control = self.control;
        self.reader.finish(&|| control.decode_elapsed())
    }
}

impl PlaybackControl {
    fn decode_elapsed(&self) -> Duration {
        self.decode_clock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .elapsed()
    }

    #[cfg(all(test, feature = "native-gui"))]
    pub(crate) fn wait_for_frame(&self, deadline: &mut Instant) -> bool {
        self.wait_for_frame_with_poll(
            deadline,
            Duration::from_secs_f64(1.0 / PROXY_FPS),
            || Ok(()),
        )
        .unwrap_or(false)
    }

    fn wait_for_frame_with_poll(
        &self,
        deadline: &mut Instant,
        frame_interval: Duration,
        poll: impl FnMut() -> Result<(), String>,
    ) -> Result<bool, String> {
        self.wait_for_frame_with_rebase(deadline, frame_interval, poll, || self.stop_audio())
    }

    fn wait_for_frame_with_rebase(
        &self,
        deadline: &mut Instant,
        frame_interval: Duration,
        mut poll: impl FnMut() -> Result<(), String>,
        mut rebase_audio: impl FnMut(),
    ) -> Result<bool, String> {
        const POLL: Duration = Duration::from_millis(20);
        let mut was_paused = false;
        loop {
            // Supervise outside the pause lock: validation/recovery can perform
            // file I/O and read the clock while UI pause/resume/stop stay free.
            if self.stop.load(Ordering::Relaxed) {
                return Ok(false);
            }
            poll()?;
            let paused = self.paused.lock().map_err(|_| "播放状态不可用")?;
            if self.stop.load(Ordering::Relaxed) {
                return Ok(false);
            }
            let delay = if *paused {
                was_paused = true;
                POLL
            } else {
                let now = Instant::now();
                // Polling, mutex contention or a paused wait can outlast a frame.
                // Rebase here, after that work, so the next frame does not catch
                // up to a deadline from before the stall or the resume.
                if was_paused || now.saturating_duration_since(*deadline) > frame_interval {
                    drop(paused);
                    // Keep audio and video aligned without holding the UI's
                    // pause lock while waiting for the audio process to exit.
                    rebase_audio();
                    let paused = self.paused.lock().map_err(|_| "播放状态不可用")?;
                    if self.stop.load(Ordering::Relaxed) {
                        return Ok(false);
                    }
                    *deadline = Instant::now();
                    if *paused {
                        was_paused = true;
                        continue;
                    }
                    return Ok(true);
                }
                let remaining = deadline.saturating_duration_since(now);
                if remaining.is_zero() {
                    return Ok(true);
                }
                remaining.min(POLL)
            };
            let (paused, _) = self
                .wake
                .wait_timeout(paused, delay)
                .map_err(|_| "播放状态不可用")?;
            drop(paused);
        }
    }

    pub(crate) fn start_audio(
        &self,
        path: &std::path::Path,
        seconds: f64,
        speed: PlaybackSpeed,
    ) -> Result<(), String> {
        let paused = self.paused.lock().map_err(|_| "播放状态不可用")?;
        if *paused || self.stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let mut audio = self.audio.lock().map_err(|_| "音频进程锁不可用")?;
        if audio.retiring {
            if let Some(child) = &mut audio.child
                && child
                    .try_wait()
                    .map_err(|error| format!("音频无法播放：{error}"))?
                    .is_none()
            {
                return Ok(());
            }
            audio.child = None;
            audio.retiring = false;
        }
        if audio.volume == 0 || audio.child.is_some() {
            return Ok(());
        }
        let executable = folder::media_tools::executable("ffplay");
        audio.child = Some(
            folder::media_tools::command(executable)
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
                .arg("-af")
                .arg(audio_tempo_filter(speed))
                .arg("-volume")
                .arg(audio.volume.to_string())
                .arg(path)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|error| format!("音频无法播放：{error}"))?,
        );
        Ok(())
    }
}

fn audio_tempo_filter(speed: PlaybackSpeed) -> String {
    // Keep each pitch-preserving stage within 0.5..=2.0. In particular,
    // atempo values above 2 can skip samples instead of blending them.
    match speed.multiplier() {
        0.25 => "atempo=0.5,atempo=0.5".into(),
        4.0 => "atempo=2,atempo=2".into(),
        value => format!("atempo={value}"),
    }
}

pub(crate) struct ProxyDecoderInput {
    pub(crate) path: PathBuf,
    pub(crate) offset_seconds: f64,
    pub(crate) has_audio: bool,
    pub(crate) playback_speed: PlaybackSpeed,
    pub(crate) proxy_size: ProxySize,
    pub(crate) cache: Arc<ProxyCache>,
}

struct FramePacing {
    deadline: Instant,
    interval: Duration,
}

impl FramePacing {
    fn new(speed: PlaybackSpeed, deadline: Instant) -> Self {
        Self {
            deadline,
            interval: Duration::from_secs_f64(1.0 / (PROXY_FPS * speed.multiplier())),
        }
    }

    fn advance(&mut self) {
        self.deadline += self.interval;
    }
}

pub(crate) fn run_proxy_decoder(
    input: ProxyDecoderInput,
    control: Arc<PlaybackControl>,
    sender: SyncSender<PlaybackEvent>,
    repaint: impl Fn() + Send + 'static,
) {
    let ProxyDecoderInput {
        path,
        offset_seconds,
        has_audio,
        playback_speed,
        proxy_size,
        cache,
    } = input;
    let mut prefetch: Option<thread::JoinHandle<Result<Option<ProxyChunk>, String>>> = None;
    let result = (|| -> Result<bool, String> {
        let (mut index, mut skip) = seek_frame(offset_seconds)?;
        let mut pacing = FramePacing::new(playback_speed, Instant::now());
        let mut audio_enabled = has_audio;
        loop {
            if !control.wait_until_playing() {
                return Ok(false);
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
                return Ok(true);
            };
            if !control.wait_until_playing() {
                return Ok(false);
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
            let mut decoder = CachedDecoder::new(
                &chunk,
                &control,
                cache.video_preferences().decode,
                proxy_size,
            )?;
            for frame_index in 0..chunk.frame_count {
                if control.stop.load(Ordering::Relaxed) {
                    return Ok(false);
                }
                let mut rgba = vec![0; proxy_size.width * proxy_size.height * 4];
                decoder.read_frame(&mut rgba)?;
                if frame_index < skip {
                    continue;
                }
                if !control.wait_for_frame_with_poll(
                    &mut pacing.deadline,
                    pacing.interval,
                    || decoder.poll(),
                )? {
                    return Ok(false);
                }
                let seconds = chunk.start_seconds + frame_index as f64 / PROXY_FPS;
                match sender.try_send(PlaybackEvent::Frame(PlaybackFrame {
                    rgba,
                    seconds,
                    size: proxy_size,
                })) {
                    Ok(()) => {
                        if audio_enabled
                            && let Err(error) = control.start_audio(&path, seconds, playback_speed)
                        {
                            audio_enabled = false;
                            let _ = sender.try_send(PlaybackEvent::Warning(error));
                        }
                        repaint();
                    }
                    Err(mpsc::TrySendError::Full(_)) => {}
                    Err(mpsc::TrySendError::Disconnected(_)) => return Ok(false),
                }
                pacing.advance();
            }
            decoder.finish()?;
            drop(decoder);
            if !full_chunk {
                return Ok(true);
            }
            index += 1;
            skip = 0;
        }
    })();
    let cancelled = control.stop.load(Ordering::Relaxed);
    if matches!(result, Ok(true)) && !cancelled {
        control.completed.store(true, Ordering::Release);
    }
    control.stop();
    let _ = finish_process(&control.process, true);
    if let Some(worker) = prefetch {
        let _ = worker.join();
    }
    let _ = finish_process(&control.encoder, true);
    if let Err(error) = result
        && !cancelled
    {
        let _ = sender.try_send(PlaybackEvent::Error(error));
        repaint();
    }
}

#[cfg(test)]
mod supervision_tests {
    use super::*;

    #[test]
    fn preview_audio_never_starts_a_player_at_zero_volume_or_while_paused_or_stopped() {
        let control = PlaybackControl::default();
        let path = std::path::Path::new("unused-preview.mp4");
        let frame = || {
            control
                .start_audio(path, 3.0, PlaybackSpeed::default())
                .unwrap()
        };
        frame();
        assert!(!control.has_audio_player());
        control.pause();
        control.set_audio_volume(75);
        frame();
        assert!(!control.has_audio_player());
        control.set_audio_volume(0);
        control.resume();
        frame();
        assert!(!control.has_audio_player());
        control.stop();
        control.set_audio_volume(25);
        frame();
        assert!(!control.has_audio_player());
    }

    #[test]
    fn playback_speed_scales_frame_deadlines_without_a_wall_clock_limit() {
        let origin = Instant::now();
        // One second of source frames must occupy these wall-clock durations.
        // Checking the production schedule catches ignored/reversed fast rates
        // without requiring the OS or a decoder to finish within a time limit.
        for (rate, expected_micros) in [
            (0.25, 4_000_000),
            (0.5, 2_000_000),
            (0.75, 1_333_333),
            (1.0, 1_000_000),
            (1.25, 800_000),
            (1.5, 666_667),
            (2.0, 500_000),
            (4.0, 250_000),
        ] {
            let mut pacing = FramePacing::new(PlaybackSpeed::try_from(rate).unwrap(), origin);
            for _ in 0..24 {
                pacing.advance();
            }
            let expected = Duration::from_micros(expected_micros);
            let actual = pacing.deadline.duration_since(origin);
            assert!(
                actual.abs_diff(expected) < Duration::from_micros(1),
                "{rate}× scheduled one source second as {actual:?}, expected {expected:?}"
            );
        }
    }

    #[test]
    fn resumed_frame_rebases_after_a_delayed_paused_poll() {
        let control = PlaybackControl::default();
        control.pause();
        let mut deadline = Instant::now();
        let mut polls = 0;
        let mut resumed_at = None;
        assert!(
            control
                .wait_for_frame_with_poll(
                    &mut deadline,
                    Duration::from_secs_f64(1.0 / PROXY_FPS),
                    || {
                        polls += 1;
                        if polls == 2 {
                            // The worker was descheduled after its last paused poll.
                            // Resume must not retain that old wall-clock deadline.
                            thread::sleep(Duration::from_millis(100));
                            control.resume();
                            resumed_at = Some(Instant::now());
                        }
                        Ok(())
                    }
                )
                .unwrap()
        );
        assert!(
            deadline >= resumed_at.unwrap(),
            "resume retained a stale frame deadline"
        );
    }

    #[test]
    fn single_resume_rebases_audio_once_and_the_next_frame_waits() {
        use std::cell::Cell;

        let control = PlaybackControl::default();
        control.pause();
        let interval = Duration::from_secs_f64(1.0 / PROXY_FPS);
        let mut deadline = Instant::now() - Duration::from_secs(1);
        let polls = Cell::new(0);
        let rebases = Cell::new(0);
        assert!(
            control
                .wait_for_frame_with_rebase(
                    &mut deadline,
                    interval,
                    || {
                        polls.set(polls.get() + 1);
                        if polls.get() == 2 {
                            control.resume();
                        }
                        Ok(())
                    },
                    || rebases.set(rebases.get() + 1),
                )
                .unwrap()
        );
        assert_eq!(polls.get(), 2);
        assert_eq!(rebases.get(), 1);

        // A new frame wait must not retain the preceding call's resume flag.
        // A distant deadline lets the poll stop it deterministically without
        // imposing a wall-clock upper bound on a loaded test machine.
        deadline += Duration::from_secs(60);
        let next_polls = Cell::new(0);
        assert!(
            !control
                .wait_for_frame_with_rebase(
                    &mut deadline,
                    interval,
                    || {
                        next_polls.set(next_polls.get() + 1);
                        if next_polls.get() == 2 {
                            control.stop();
                        }
                        Ok(())
                    },
                    || rebases.set(rebases.get() + 1),
                )
                .unwrap(),
            "a resumed frame incorrectly made the next frame publish early"
        );
        assert_eq!(next_polls.get(), 2);
        assert_eq!(
            rebases.get(),
            1,
            "one resume restarted audio more than once"
        );
    }

    #[test]
    fn delayed_decoder_poll_rebases_the_frame_deadline() {
        let control = PlaybackControl::default();
        let mut deadline = Instant::now();
        let mut poll_finished_at = None;
        assert!(
            control
                .wait_for_frame_with_poll(
                    &mut deadline,
                    Duration::from_secs_f64(1.0 / PROXY_FPS),
                    || {
                        // Recovery or scheduling may stall after the caller's clock
                        // check. The final pacing decision must observe this delay.
                        thread::sleep(Duration::from_millis(100));
                        poll_finished_at = Some(Instant::now());
                        Ok(())
                    }
                )
                .unwrap()
        );
        assert!(
            deadline >= poll_finished_at.unwrap(),
            "decoder poll retained a stale frame deadline"
        );
    }

    #[test]
    fn audio_rebase_rechecks_pause_before_publishing_a_frame() {
        use std::cell::Cell;

        let control = PlaybackControl::default();
        let mut deadline = Instant::now() - Duration::from_secs(1);
        let polls = Cell::new(0);
        let rebases = Cell::new(0);
        assert!(
            control
                .wait_for_frame_with_rebase(
                    &mut deadline,
                    Duration::from_secs_f64(1.0 / PROXY_FPS),
                    || {
                        polls.set(polls.get() + 1);
                        if polls.get() == 2 {
                            assert!(*control.paused.lock().unwrap());
                            control.resume();
                        }
                        Ok(())
                    },
                    || {
                        rebases.set(rebases.get() + 1);
                        assert!(control.paused.try_lock().is_ok());
                        if rebases.get() == 1 {
                            // The UI pauses while audio cleanup is in progress.
                            control.pause();
                        }
                    },
                )
                .unwrap()
        );
        assert_eq!(
            polls.get(),
            2,
            "a frame escaped the new pause during audio cleanup"
        );
        assert_eq!(rebases.get(), 2);
    }

    #[test]
    fn playback_speed_audio_filters_produce_the_matching_duration() {
        let executable = folder::media_tools::executable("ffmpeg");
        match std::process::Command::new(&executable)
            .arg("-version")
            .output()
        {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("FFmpeg unavailable; skipping playback speed audio integration test");
                return;
            }
            result => assert!(result.unwrap().status.success()),
        }
        for rate in [0.25, 0.5, 1.5, 2.0, 4.0] {
            let output = std::process::Command::new(&executable)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-nostdin",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=440:sample_rate=48000:duration=2",
                    "-af",
                ])
                .arg(audio_tempo_filter(PlaybackSpeed::try_from(rate).unwrap()))
                .args(["-f", "s16le", "-ac", "1", "pipe:1"])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let seconds = output.stdout.len() as f64 / (48_000.0 * 2.0);
            // atempo has bounded filter latency at the ends of a finite clip.
            assert!((seconds - 2.0 / rate).abs() < 0.15, "{rate}: {seconds}");
        }
    }

    #[test]
    fn paused_pacing_supervises_without_holding_the_control_lock() {
        let control = PlaybackControl::default();
        control.pause();
        let frozen = control.decode_elapsed();
        let mut polls = 0;
        let mut deadline = Instant::now();
        assert!(
            control
                .wait_for_frame_with_poll(
                    &mut deadline,
                    Duration::from_secs_f64(1.0 / PROXY_FPS),
                    || {
                        assert!(control.paused.try_lock().is_ok());
                        assert_eq!(control.decode_elapsed(), frozen);
                        polls += 1;
                        if polls == 3 {
                            control.resume();
                        }
                        Ok(())
                    }
                )
                .unwrap()
        );
        assert_eq!(polls, 3);
        assert!(control.decode_elapsed() >= frozen);
    }
}
