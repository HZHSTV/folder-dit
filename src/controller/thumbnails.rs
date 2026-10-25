//! Shared, bounded thumbnail scheduling for both browser and native views.
use super::*;
use crate::services::media::load_thumbnail_with_cancel;
use folder::preferences::AccelerationMode;
use folder::video_decode::ThumbnailError;
use std::collections::{HashMap, VecDeque};

const MAX_ACTIVE: usize = 4;
const MAX_PENDING: usize = 512;
const POLL: Duration = Duration::from_millis(25);

type ThumbnailResult = Result<DecodedImage, ThumbnailError>;

#[derive(Default)]
pub(super) struct ThumbnailWork {
    epoch: u64,
    queue: VecDeque<ThumbnailRequest>,
    failed_retries: VecDeque<ThumbnailRequest>,
    active: Vec<ThumbnailJob>,
    sources: ThumbnailSources,
}

#[derive(Default)]
struct ThumbnailSources {
    scope: Option<ThumbnailSourceScope>,
    indices: HashMap<PathBuf, usize>,
    #[cfg(test)]
    builds: usize,
}

#[derive(PartialEq, Eq)]
struct ThumbnailSourceScope {
    root: Option<PathBuf>,
    generation: u64,
    count: usize,
}

#[derive(Clone)]
struct ThumbnailRequest {
    path: PathBuf,
    media_type: folder::MediaType,
    decode: AccelerationMode,
    root: Option<PathBuf>,
    generation: u64,
    epoch: u64,
    retries: u32,
    ready_at: Instant,
}

struct ThumbnailJob {
    request: ThumbnailRequest,
    cancel: Arc<AtomicBool>,
    worker: thread::JoinHandle<ThumbnailResult>,
}

impl Controller {
    /// False leaves ownership with the caller, which must retry when capacity
    /// returns. Accepted requests remain owned here across temporary contention.
    pub(crate) fn request_thumbnail(
        &mut self,
        path: PathBuf,
        media_type: folder::MediaType,
        repaint: &Repaint,
    ) -> bool {
        if self.model.scanning || self.organization_running() {
            return false;
        }
        if self.model.thumbnails.contains_key(&path)
            || self.pending_thumbnails.contains(&path)
            || self.failed_thumbnails.contains(&path)
        {
            return true;
        }
        if self.pending_thumbnails.len() >= MAX_PENDING {
            return false;
        }
        self.pending_thumbnails.insert(path.clone());
        self.thumbnail_work.queue.push_back(ThumbnailRequest {
            path,
            media_type,
            decode: self.model.preferences.video.decode,
            root: self.model.project_root.clone(),
            generation: self.model.scan_generation,
            epoch: self.thumbnail_work.epoch,
            retries: 0,
            ready_at: Instant::now(),
        });
        repaint.request_repaint();
        true
    }

    fn thumbnail_scope_matches(&self, request: &ThumbnailRequest) -> bool {
        request.epoch == self.thumbnail_work.epoch
            && request.generation == self.model.scan_generation
            && request.root == self.model.project_root
    }

    fn thumbnail_source_exists(&self, request: &ThumbnailRequest) -> bool {
        self.thumbnail_work
            .sources
            .indices
            .get(&request.path)
            .and_then(|&index| self.model.items.get(index))
            .is_some_and(|item| {
                item.absolute_path == request.path && item.media_type == request.media_type
            })
    }

    fn refresh_thumbnail_sources(&mut self) {
        // A scan increments its generation before replacing items. Build only
        // after it finishes, so that generation always indexes the new list.
        if self.model.scanning {
            return;
        }
        let scope = ThumbnailSourceScope {
            root: self.model.project_root.clone(),
            generation: self.model.scan_generation,
            count: self.model.items.len(),
        };
        if self.thumbnail_work.sources.scope.as_ref() == Some(&scope) {
            return;
        }
        self.thumbnail_work.sources.indices = self
            .model
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| (item.absolute_path.clone(), index))
            .collect();
        self.thumbnail_work.sources.scope = Some(scope);
        #[cfg(test)]
        {
            self.thumbnail_work.sources.builds += 1;
        }
    }

    pub(super) fn poll_thumbnails(&mut self, repaint: &Repaint) {
        self.poll_thumbnails_with(repaint, Instant::now(), |request, cancel, repaint| {
            let path = request.path.clone();
            let media_type = request.media_type;
            let decode = request.decode;
            thread::spawn(move || {
                let result = load_thumbnail_with_cancel(&path, media_type, decode, &cancel);
                repaint.request_repaint();
                result
            })
        });
    }

    fn poll_thumbnails_with(
        &mut self,
        repaint: &Repaint,
        now: Instant,
        mut spawn: impl FnMut(
            &ThumbnailRequest,
            Arc<AtomicBool>,
            Repaint,
        ) -> thread::JoinHandle<ThumbnailResult>,
    ) {
        self.refresh_thumbnail_sources();
        let mut index = 0;
        while index < self.thumbnail_work.active.len() {
            if !self.thumbnail_work.active[index].worker.is_finished() {
                index += 1;
                continue;
            }
            let job = self.thumbnail_work.active.swap_remove(index);
            let result = job
                .worker
                .join()
                .unwrap_or_else(|_| Err(ThumbnailError::Failed("缩略图工作线程异常退出".into())));
            let mut request = job.request;
            // Validate identity before removing a path from pending: an old
            // scan may share the same source path with a newer queued request.
            if !self.thumbnail_scope_matches(&request) {
                continue;
            }
            if !self.thumbnail_source_exists(&request) {
                self.pending_thumbnails.remove(&request.path);
                continue;
            }
            match result {
                Ok(image) => {
                    self.pending_thumbnails.remove(&request.path);
                    self.model.thumbnails.insert(request.path, image);
                }
                Err(ThumbnailError::Busy) => {
                    request.retries = request.retries.saturating_add(1);
                    let millis = (250_u64 << request.retries.saturating_sub(1).min(5)).min(5_000);
                    request.ready_at = now + Duration::from_millis(millis);
                    self.thumbnail_work.queue.push_back(request);
                }
                Err(ThumbnailError::Cancelled) => {
                    self.pending_thumbnails.remove(&request.path);
                }
                Err(ThumbnailError::Failed(_)) => {
                    self.pending_thumbnails.remove(&request.path);
                    self.failed_thumbnails.insert(request.path);
                }
            }
        }

        if !self.model.scanning && !self.organization_running() {
            self.admit_failed_thumbnail_retries();
            while self.thumbnail_work.active.len() < MAX_ACTIVE {
                let Some(index) = self
                    .thumbnail_work
                    .queue
                    .iter()
                    .position(|request| request.ready_at <= now)
                else {
                    break;
                };
                let request = self.thumbnail_work.queue.remove(index).unwrap();
                if !self.thumbnail_scope_matches(&request) {
                    continue;
                }
                if !self.thumbnail_source_exists(&request) {
                    self.pending_thumbnails.remove(&request.path);
                    continue;
                }
                let cancel = Arc::new(AtomicBool::new(false));
                let worker = spawn(&request, Arc::clone(&cancel), repaint.clone());
                self.thumbnail_work.active.push(ThumbnailJob {
                    request,
                    cancel,
                    worker,
                });
            }
        }
        // A worker can request repaint just before its handle becomes finished.
        // Poll active handles, and wake a quiet native view for queued retries.
        if !self.thumbnail_work.active.is_empty() {
            repaint.request_repaint_after(POLL);
        } else if !self.organization_running()
            && let Some(ready_at) = self
                .thumbnail_work
                .queue
                .iter()
                .chain(self.thumbnail_work.failed_retries.iter())
                .map(|request| request.ready_at)
                .min()
        {
            repaint.request_repaint_after(ready_at.saturating_duration_since(now));
        }
    }

    pub(super) fn cancel_thumbnails(&mut self) {
        self.thumbnail_work.epoch = self.thumbnail_work.epoch.wrapping_add(1);
        self.thumbnail_work.queue.clear();
        self.thumbnail_work.failed_retries.clear();
        self.pending_thumbnails.clear();
        for job in &self.thumbnail_work.active {
            job.cancel.store(true, Ordering::Release);
        }
        // Keep canceled handles in active until they actually finish. Repeated
        // rescans must not evade the worker cap while cleanup is still running.
    }

    pub(super) fn restart_thumbnails(&mut self) {
        self.refresh_thumbnail_sources();
        let requests: Vec<_> = self
            .thumbnail_work
            .queue
            .iter()
            .chain(self.thumbnail_work.active.iter().map(|job| &job.request))
            .filter(|request| {
                self.thumbnail_scope_matches(request) && self.thumbnail_source_exists(request)
            })
            .cloned()
            .collect();
        let failed_retries: Vec<_> = self
            .thumbnail_work
            .failed_retries
            .iter()
            .filter(|request| {
                self.thumbnail_scope_matches(request) && self.thumbnail_source_exists(request)
            })
            .cloned()
            .collect();
        self.cancel_thumbnails();
        for mut request in requests {
            if self.pending_thumbnails.insert(request.path.clone()) {
                request.decode = self.model.preferences.video.decode;
                request.epoch = self.thumbnail_work.epoch;
                request.retries = 0;
                request.ready_at = Instant::now();
                self.thumbnail_work.queue.push_back(request);
            }
        }
        for mut request in failed_retries {
            request.decode = self.model.preferences.video.decode;
            request.epoch = self.thumbnail_work.epoch;
            self.thumbnail_work.failed_retries.push_back(request);
        }
    }

    pub(super) fn restart_thumbnails_for_decode_change(&mut self) {
        // Unadmitted retries remain in failed_thumbnails, so rebuild them once
        // for this mode. The browser will not repeat its accepted requests.
        self.thumbnail_work.failed_retries.clear();
        self.restart_thumbnails();
        self.thumbnail_work.failed_retries = self
            .model
            .items
            .iter()
            .filter(|item| {
                item.media_type == folder::MediaType::Video
                    && self.failed_thumbnails.contains(&item.absolute_path)
            })
            .map(|item| ThumbnailRequest {
                path: item.absolute_path.clone(),
                media_type: item.media_type,
                decode: self.model.preferences.video.decode,
                root: self.model.project_root.clone(),
                generation: self.model.scan_generation,
                epoch: self.thumbnail_work.epoch,
                retries: 0,
                ready_at: Instant::now(),
            })
            .collect();
        self.admit_failed_thumbnail_retries();
    }

    fn admit_failed_thumbnail_retries(&mut self) {
        if self.model.scanning || self.organization_running() {
            return;
        }
        // A project may have more failures than the pending limit. Preserve
        // that acknowledged demand without exceeding the normal worker queue.
        while self.pending_thumbnails.len() < MAX_PENDING {
            let Some(request) = self.thumbnail_work.failed_retries.pop_front() else {
                break;
            };
            if !self.thumbnail_scope_matches(&request)
                || !self.thumbnail_source_exists(&request)
                || self.model.thumbnails.contains_key(&request.path)
                || self.pending_thumbnails.contains(&request.path)
            {
                continue;
            }
            self.failed_thumbnails.remove(&request.path);
            self.pending_thumbnails.insert(request.path.clone());
            self.thumbnail_work.queue.push_back(request);
        }
    }

    pub(super) fn drain_thumbnails(&mut self) {
        // Only shutdown waits at all. Give cancellable media subprocesses time
        // to reap, without waiting indefinitely for a filesystem image read.
        let deadline = Instant::now() + Duration::from_millis(500);
        while !self.thumbnail_work.active.is_empty() {
            let mut index = 0;
            while index < self.thumbnail_work.active.len() {
                if self.thumbnail_work.active[index].worker.is_finished() {
                    let job = self.thumbnail_work.active.swap_remove(index);
                    let _ = job.worker.join();
                } else {
                    index += 1;
                }
            }
            if self.thumbnail_work.active.is_empty() || Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn fixture(count: usize) -> Controller {
        let mut controller = Controller::default();
        let root = std::env::temp_dir().join("folder-thumbnail-scheduler-fixture");
        controller.model.project_root = Some(root.clone());
        controller.model.items = (0..count)
            .map(|index| folder::MediaItem {
                relative_path: PathBuf::from(format!("{index}.mp4")),
                absolute_path: root.join(format!("{index}.mp4")),
                media_type: folder::MediaType::Video,
                status: folder::MediaStatus::Ready,
                size: 1,
                modified: None,
                metadata: None,
                probe_error: None,
            })
            .collect();
        controller
    }

    fn request(controller: &mut Controller, index: usize) -> bool {
        controller.request_thumbnail(
            controller.model.items[index].absolute_path.clone(),
            folder::MediaType::Video,
            &Repaint::default(),
        )
    }

    fn image(value: u8) -> DecodedImage {
        DecodedImage {
            size: [1, 1],
            rgba: vec![value; 4],
        }
    }

    fn finished(result: ThumbnailResult) -> thread::JoinHandle<ThumbnailResult> {
        let worker = thread::spawn(move || result);
        wait_until(|| worker.is_finished());
        worker
    }

    fn wait_until(mut predicate: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !predicate() {
            assert!(Instant::now() < deadline, "fixture worker did not finish");
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn source_request(controller: &Controller, index: usize) -> ThumbnailRequest {
        let item = &controller.model.items[index];
        ThumbnailRequest {
            path: item.absolute_path.clone(),
            media_type: item.media_type,
            decode: controller.model.preferences.video.decode,
            root: controller.model.project_root.clone(),
            generation: controller.model.scan_generation,
            epoch: controller.thumbnail_work.epoch,
            retries: 0,
            ready_at: Instant::now(),
        }
    }

    #[test]
    fn large_project_reuses_source_index_across_requests_and_selection_changes() {
        let mut controller = fixture(10_000);
        controller.refresh_thumbnail_sources();
        for index in 0..controller.model.items.len() {
            controller.model.selected = Some(index);
            controller.refresh_thumbnail_sources();
            let request = source_request(&controller, index);
            assert!(controller.thumbnail_source_exists(&request));
            assert_eq!(
                controller.thumbnail_work.sources.indices[&request.path],
                index
            );
        }
        assert_eq!(controller.thumbnail_work.sources.builds, 1);
        // Path and type are still checked against the indexed item itself.
        // Unexpected in-place edits cannot turn a stale index into acceptance.
        let request = source_request(&controller, 0);
        controller.model.items[0].media_type = folder::MediaType::Image;
        assert!(!controller.thumbnail_source_exists(&request));
        controller.model.items[0].media_type = request.media_type;
        controller.model.items[0].absolute_path = PathBuf::from("different.mp4");
        assert!(!controller.thumbnail_source_exists(&request));
        assert_eq!(controller.thumbnail_work.sources.builds, 1);
    }

    #[test]
    fn source_index_waits_for_completed_scan_and_rebuilds_for_project_changes() {
        let mut controller = fixture(2);
        controller.refresh_thumbnail_sources();
        let old = source_request(&controller, 1);
        controller.model.scanning = true;
        controller.model.scan_generation += 1;
        controller.cancel_thumbnails();
        controller.refresh_thumbnail_sources();
        assert_eq!(controller.thumbnail_work.sources.builds, 1);
        for item in &mut controller.model.items {
            item.absolute_path = item.absolute_path.with_extension("mov");
        }
        controller.model.scanning = false;
        controller.refresh_thumbnail_sources();
        assert_eq!(controller.thumbnail_work.sources.builds, 2);
        assert!(!controller.thumbnail_source_exists(&old));
        assert!(controller.thumbnail_source_exists(&source_request(&controller, 1)));
        controller.model.project_root = Some(PathBuf::from("another-project"));
        controller.refresh_thumbnail_sources();
        assert_eq!(controller.thumbnail_work.sources.builds, 3);
    }

    #[test]
    fn removal_reindexes_shifted_items_before_accepting_worker_results() {
        let mut controller = fixture(3);
        let removed = controller.model.items[0].absolute_path.clone();
        let retained = controller.model.items[2].absolute_path.clone();
        assert!(request(&mut controller, 0));
        assert!(request(&mut controller, 2));
        controller.poll_thumbnails_with(&Repaint::default(), Instant::now(), |_, _, _| {
            finished(Ok(image(4)))
        });
        controller.model.items.remove(0);
        controller.poll_thumbnails_with(&Repaint::default(), Instant::now(), |_, _, _| {
            panic!("completed requests must not be restarted")
        });
        assert_eq!(controller.thumbnail_work.sources.builds, 2);
        assert_eq!(controller.thumbnail_work.sources.indices[&retained], 1);
        assert!(!controller.model.thumbnails.contains_key(&removed));
        assert_eq!(controller.model.thumbnails.get(&retained), Some(&image(4)));
        assert!(controller.pending_thumbnails.is_empty());
    }

    #[test]
    fn worker_and_queue_bounds_survive_rescans_with_the_same_paths() {
        let mut controller = fixture(MAX_PENDING + 1);
        for index in 0..MAX_PENDING {
            assert!(request(&mut controller, index));
        }
        assert!(!request(&mut controller, MAX_PENDING));
        let mut releases = Vec::new();
        controller.poll_thumbnails_with(&Repaint::default(), Instant::now(), |_, _, _| {
            let (release, wait) = mpsc::channel();
            releases.push(release);
            thread::spawn(move || {
                let _ = wait.recv();
                Ok(image(1))
            })
        });
        assert_eq!(controller.thumbnail_work.active.len(), MAX_ACTIVE);
        assert_eq!(
            controller.thumbnail_work.queue.len(),
            MAX_PENDING - MAX_ACTIVE
        );

        for _ in 0..3 {
            controller.model.scan_generation += 1;
            controller.cancel_thumbnails();
            assert!(
                controller
                    .thumbnail_work
                    .active
                    .iter()
                    .all(|job| { job.cancel.load(Ordering::Acquire) })
            );
            for index in 0..MAX_ACTIVE {
                assert!(request(&mut controller, index));
            }
            controller.poll_thumbnails_with(&Repaint::default(), Instant::now(), |_, _, _| {
                panic!("obsolete workers must continue to occupy their slots")
            });
            assert_eq!(controller.thumbnail_work.active.len(), MAX_ACTIVE);
        }
        for release in releases {
            release.send(()).unwrap();
        }
        wait_until(|| {
            controller
                .thumbnail_work
                .active
                .iter()
                .all(|job| job.worker.is_finished())
        });
        controller.poll_thumbnails_with(&Repaint::default(), Instant::now(), |_, _, _| {
            finished(Ok(image(2)))
        });
        // The old generation's completed pixels cannot remove newer pending
        // requests for the identical paths or enter the new image cache.
        assert!(controller.model.thumbnails.is_empty());
        assert_eq!(controller.pending_thumbnails.len(), MAX_ACTIVE);
        controller.poll_thumbnails_with(&Repaint::default(), Instant::now(), |_, _, _| {
            panic!("all new requests already have workers")
        });
        assert_eq!(controller.model.thumbnails.len(), MAX_ACTIVE);
        assert!(
            controller
                .model
                .thumbnails
                .values()
                .all(|value| *value == image(2))
        );
        assert!(controller.pending_thumbnails.is_empty());
    }

    #[test]
    fn busy_retries_after_backoff_without_a_new_view_request() {
        let mut controller = fixture(1);
        assert!(request(&mut controller, 0));
        let now = Instant::now();
        let delays = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&delays);
        let repaint = Repaint::new(move |delay| recorded.lock().unwrap().push(delay));
        controller
            .poll_thumbnails_with(&repaint, now, |_, _, _| finished(Err(ThumbnailError::Busy)));
        controller.poll_thumbnails_with(&repaint, now, |_, _, _| panic!("busy work must back off"));
        assert!(controller.failed_thumbnails.is_empty());
        assert_eq!(controller.pending_thumbnails.len(), 1);
        assert_eq!(controller.thumbnail_work.queue.len(), 1);
        assert_eq!(
            delays.lock().unwrap().last(),
            Some(&Duration::from_millis(250))
        );
        controller.poll_thumbnails_with(&repaint, now + Duration::from_millis(249), |_, _, _| {
            panic!("retry started before its deadline")
        });
        controller.poll_thumbnails_with(&repaint, now + Duration::from_millis(250), |_, _, _| {
            finished(Ok(image(3)))
        });
        controller.poll_thumbnails_with(&repaint, now + Duration::from_millis(250), |_, _, _| {
            panic!("completed work was resubmitted")
        });
        assert_eq!(controller.model.thumbnails.len(), 1);
        assert!(controller.pending_thumbnails.is_empty());
        assert!(controller.failed_thumbnails.is_empty());
    }

    #[test]
    fn permanent_media_failures_are_cached_but_cancellation_is_not() {
        for error in [
            ThumbnailError::Failed("malformed media".into()),
            ThumbnailError::Cancelled,
        ] {
            let mut controller = fixture(1);
            assert!(request(&mut controller, 0));
            controller.poll_thumbnails_with(&Repaint::default(), Instant::now(), |_, _, _| {
                finished(Err(error.clone()))
            });
            controller.poll_thumbnails_with(&Repaint::default(), Instant::now(), |_, _, _| {
                panic!("failures must not immediately spin")
            });
            assert_eq!(
                controller.failed_thumbnails.len(),
                usize::from(matches!(error, ThumbnailError::Failed(_)))
            );
            assert!(controller.pending_thumbnails.is_empty());
            assert!(request(&mut controller, 0));
            assert_eq!(
                controller.thumbnail_work.queue.len(),
                usize::from(error == ThumbnailError::Cancelled)
            );
        }
    }

    #[test]
    fn decode_mode_change_requeues_acknowledged_work_and_rejects_old_pixels() {
        let mut controller = fixture(1);
        controller.model.preferences.video.decode = AccelerationMode::Hardware;
        assert!(request(&mut controller, 0));
        controller.poll_thumbnails_with(&Repaint::default(), Instant::now(), |_, _, _| {
            finished(Ok(image(1)))
        });
        controller.model.preferences.video.decode = AccelerationMode::Software;
        controller.restart_thumbnails();
        assert_eq!(controller.pending_thumbnails.len(), 1);
        controller.poll_thumbnails_with(&Repaint::default(), Instant::now(), |request, _, _| {
            assert_eq!(request.decode, AccelerationMode::Software);
            finished(Ok(image(2)))
        });
        assert!(controller.model.thumbnails.is_empty());
        controller.poll_thumbnails_with(&Repaint::default(), Instant::now(), |_, _, _| {
            panic!("new decoder already completed")
        });
        assert_eq!(controller.model.thumbnails.values().next(), Some(&image(2)));
    }

    #[test]
    fn decode_mode_change_recovers_failed_videos_without_new_view_requests() {
        let mut controller = fixture(4);
        controller.model.preferences.video.decode = AccelerationMode::Hardware;
        controller.model.items[1].media_type = folder::MediaType::Image;
        let failed_video = controller.model.items[0].absolute_path.clone();
        let failed_image = controller.model.items[1].absolute_path.clone();
        let delivered_video = controller.model.items[2].absolute_path.clone();
        let old_worker = controller.model.items[3].absolute_path.clone();
        assert!(request(&mut controller, 0));
        controller.poll_thumbnails_with(&Repaint::default(), Instant::now(), |_, _, _| {
            finished(Err(ThumbnailError::Failed("hardware failed".into())))
        });
        controller.poll_thumbnails_with(&Repaint::default(), Instant::now(), |_, _, _| {
            panic!("permanent failure must wait for a mode change")
        });
        assert!(controller.failed_thumbnails.contains(&failed_video));
        controller.failed_thumbnails.insert(failed_image.clone());
        // IPC keeps this empty marker after sending the pixels to the browser.
        let delivered = DecodedImage {
            size: [1, 1],
            rgba: Vec::new(),
        };
        controller
            .model
            .thumbnails
            .insert(delivered_video.clone(), delivered.clone());
        assert!(request(&mut controller, 3));
        controller.poll_thumbnails_with(&Repaint::default(), Instant::now(), |_, _, _| {
            finished(Err(ThumbnailError::Failed("late hardware failure".into())))
        });

        controller.model.preferences.video.decode = AccelerationMode::Software;
        controller.restart_thumbnails_for_decode_change();
        assert!(!controller.failed_thumbnails.contains(&failed_video));
        assert!(controller.pending_thumbnails.contains(&failed_video));
        assert!(controller.pending_thumbnails.contains(&old_worker));
        let mut retried = Vec::new();
        controller.poll_thumbnails_with(&Repaint::default(), Instant::now(), |request, _, _| {
            assert_eq!(request.decode, AccelerationMode::Software);
            retried.push(request.path.clone());
            finished(Ok(image(9)))
        });
        assert_eq!(retried.len(), 2);
        assert!(retried.contains(&failed_video));
        assert!(retried.contains(&old_worker));
        controller.poll_thumbnails_with(&Repaint::default(), Instant::now(), |_, _, _| {
            panic!("new decoder already completed")
        });
        assert_eq!(controller.model.thumbnails[&failed_video], image(9));
        assert_eq!(controller.model.thumbnails[&old_worker], image(9));
        assert_eq!(controller.model.thumbnails[&delivered_video], delivered);
        assert_eq!(controller.failed_thumbnails, HashSet::from([failed_image]));
        assert!(controller.pending_thumbnails.is_empty());
    }

    #[test]
    fn failed_video_retries_preserve_bounds_and_survive_restarts() {
        let count = MAX_PENDING + 6;
        let mut controller = fixture(count);
        controller.failed_thumbnails = controller
            .model
            .items
            .iter()
            .map(|item| item.absolute_path.clone())
            .collect();
        controller.model.preferences.video.decode = AccelerationMode::Software;
        controller.restart_thumbnails_for_decode_change();
        assert_eq!(controller.pending_thumbnails.len(), MAX_PENDING);
        assert_eq!(controller.thumbnail_work.failed_retries.len(), 6);
        // Organization can restart work, and another mode change can follow
        // before capacity returns. Neither transition may lose accepted demand.
        controller.restart_thumbnails();
        controller.model.preferences.video.decode = AccelerationMode::Hardware;
        controller.restart_thumbnails_for_decode_change();
        assert_eq!(controller.pending_thumbnails.len(), MAX_PENDING);
        assert_eq!(controller.thumbnail_work.failed_retries.len(), 6);

        let failed_again = controller.model.items[0].absolute_path.clone();
        let mut attempted = HashSet::new();
        for _ in 0..=count.div_ceil(MAX_ACTIVE) {
            controller.poll_thumbnails_with(
                &Repaint::default(),
                Instant::now(),
                |request, _, _| {
                    assert_eq!(request.decode, AccelerationMode::Hardware);
                    assert!(attempted.insert(request.path.clone()), "duplicate retry");
                    if request.path == failed_again {
                        finished(Err(ThumbnailError::Failed("still invalid".into())))
                    } else {
                        finished(Ok(image(5)))
                    }
                },
            );
            assert!(controller.pending_thumbnails.len() <= MAX_PENDING);
            assert!(controller.thumbnail_work.active.len() <= MAX_ACTIVE);
        }
        assert_eq!(attempted.len(), count);
        assert_eq!(controller.model.thumbnails.len(), count - 1);
        assert_eq!(controller.failed_thumbnails, HashSet::from([failed_again]));
        assert!(controller.pending_thumbnails.is_empty());
        assert!(controller.thumbnail_work.failed_retries.is_empty());
    }

    #[test]
    fn removed_pending_sources_wake_the_remaining_failed_retry() {
        let mut controller = fixture(MAX_PENDING + 1);
        controller.failed_thumbnails = controller
            .model
            .items
            .iter()
            .map(|item| item.absolute_path.clone())
            .collect();
        controller.restart_thumbnails_for_decode_change();
        let remaining = controller.model.items.pop().unwrap();
        controller.model.items = vec![remaining.clone()];
        let delays = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&delays);
        let repaint = Repaint::new(move |delay| recorded.lock().unwrap().push(delay));
        controller.poll_thumbnails_with(&repaint, Instant::now(), |_, _, _| {
            panic!("removed sources must not start workers")
        });
        assert!(controller.pending_thumbnails.is_empty());
        assert_eq!(controller.thumbnail_work.failed_retries.len(), 1);
        assert_eq!(delays.lock().unwrap().last(), Some(&Duration::ZERO));
        controller.poll_thumbnails_with(&repaint, Instant::now(), |request, _, _| {
            assert_eq!(request.path, remaining.absolute_path);
            finished(Ok(image(7)))
        });
        controller.poll_thumbnails_with(&repaint, Instant::now(), |_, _, _| {
            panic!("remaining retry already completed")
        });
        assert_eq!(
            controller.model.thumbnails[&remaining.absolute_path],
            image(7)
        );
    }

    #[test]
    fn shutdown_cancels_and_drains_workers_before_returning() {
        let mut controller = fixture(1);
        assert!(request(&mut controller, 0));
        let cleaned = Arc::new(AtomicBool::new(false));
        controller.poll_thumbnails_with(&Repaint::default(), Instant::now(), |_, cancel, _| {
            let cleaned = Arc::clone(&cleaned);
            thread::spawn(move || {
                while !cancel.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(1));
                }
                cleaned.store(true, Ordering::Release);
                Err(ThumbnailError::Cancelled)
            })
        });
        drop(controller);
        assert!(cleaned.load(Ordering::Acquire));
    }
}
