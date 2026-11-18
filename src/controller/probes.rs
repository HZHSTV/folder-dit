//! Probe admission and completion are owned by the controller, across rescans.
use super::*;
use std::collections::hash_map::Entry;
use std::path::Path;

impl Controller {
    pub(crate) fn reserve_video_probes(
        &mut self,
        paths: impl IntoIterator<Item = PathBuf>,
    ) -> Vec<PathBuf> {
        paths
            .into_iter()
            .filter(|path| {
                if let Entry::Vacant(entry) = self.pending_probes.entry(path.clone()) {
                    entry.insert(self.model.scan_generation);
                    true
                } else {
                    false
                }
            })
            .collect()
    }

    pub(crate) fn missing_video_probe_paths(&self) -> Vec<PathBuf> {
        self.model
            .items
            .iter()
            .filter(|item| {
                item.media_type == folder::MediaType::Video
                    && item.metadata.is_none()
                    && item.probe_error.is_none()
            })
            .map(|item| item.absolute_path.clone())
            .collect()
    }

    pub(crate) fn start_media_probes(
        &mut self,
        video_paths: Vec<PathBuf>,
        image_paths: Vec<PathBuf>,
        context: &Repaint,
    ) {
        let video_paths = self.reserve_video_probes(video_paths);
        if video_paths.is_empty() && image_paths.is_empty() {
            return;
        }
        let generation = self.model.scan_generation;
        let sender = self.worker_sender.clone();
        let context = context.clone();
        thread::spawn(move || {
            for path in video_paths {
                let result = folder::probe_media(&path);
                if sender
                    .send(WorkerResult::Probe(generation, path, result))
                    .is_err()
                {
                    return;
                }
                context.request_repaint();
            }
            for path in image_paths {
                let result = image::image_dimensions(&path).map_err(|error| error.to_string());
                if sender
                    .send(WorkerResult::ImageValidation(generation, path, result))
                    .is_err()
                {
                    return;
                }
                context.request_repaint();
            }
        });
    }

    /// Retire only the worker that owns this path. A stale completion may free
    /// the path for a fresh probe, but must never publish stale data or release
    /// another generation's reservation (including work queued in a batch).
    pub(crate) fn finish_video_probe(
        &mut self,
        generation: u64,
        path: &Path,
        result: Result<folder::MediaMetadata, folder::ProbeError>,
    ) -> bool {
        if self.pending_probes.get(path) != Some(&generation) {
            return false;
        }
        self.pending_probes.remove(path);
        let Some(item) = self
            .model
            .items
            .iter_mut()
            .find(|item| item.absolute_path == path)
        else {
            return false;
        };
        if generation == self.model.scan_generation {
            match result {
                Ok(metadata) => item.metadata = Some(metadata),
                Err(error) => item.probe_error = Some(error.to_string()),
            }
            self.model.invalidate_video_map();
            false
        } else {
            // Scan completion schedules the current inventory if it is still
            // being read. Otherwise also retry nonselected retained sources.
            !self.model.scanning
                && item.media_type == folder::MediaType::Video
                && item.metadata.is_none()
                && item.probe_error.is_none()
        }
    }
}
