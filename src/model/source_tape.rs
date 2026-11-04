use super::{AppModel, ProxySource};
use folder::media_tree::MediaTree;
use folder::preferences::FileView;
use folder::proxy::PROXY_FPS;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::sync::Arc;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SourceTapeSegment {
    pub(crate) index: usize,
    pub(crate) start: f64,
    pub(crate) duration: f64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SourceTape {
    pub(crate) segments: Vec<SourceTapeSegment>,
    pub(crate) duration: f64,
    pub(crate) seconds: Option<f64>,
    pub(crate) excluded_count: usize,
    pub(crate) revision: String,
}

// Cache only the immutable segment definition. Playhead position is derived
// separately, so playback ticks neither hash paths nor rebuild another tree.
pub(super) struct CachedTape {
    inputs: Vec<TapeInput>,
    tape: Arc<SourceTape>,
}

struct TapeInput {
    index: usize,
    source: Option<(ProxySource, u64)>,
}

fn eligible_duration(item: &folder::MediaItem) -> Option<f64> {
    (item.media_type == folder::MediaType::Video)
        .then(|| {
            item.metadata
                .as_ref()
                .and_then(|metadata| metadata.duration_seconds)
        })
        .flatten()
        .filter(|duration| duration.is_finite() && *duration > 0.0 && *duration <= u32::MAX as f64)
}

impl TapeInput {
    fn new(index: usize, item: &folder::MediaItem) -> Self {
        Self {
            index,
            source: eligible_duration(item)
                .map(|duration| (ProxySource::from(item), duration.to_bits())),
        }
    }

    fn matches(&self, index: usize, item: &folder::MediaItem) -> bool {
        self.index == index
            && match (&self.source, eligible_duration(item)) {
                (None, None) => true,
                (Some((source, duration)), Some(current)) => {
                    *duration == current.to_bits()
                        && source.path == item.absolute_path
                        && source.bytes == item.size
                        && source.modified == item.modified
                }
                _ => false,
            }
    }
}

impl SourceTapeSegment {
    pub(crate) fn last_frame_seconds(&self) -> f64 {
        ((self.duration * PROXY_FPS - 1e-7).ceil() - 1.0).max(0.0) / PROXY_FPS
    }
}

impl SourceTape {
    /// Exact internal boundaries belong to the following source. The end of
    /// the tape resolves to the final available preview frame, never beyond EOF.
    pub(crate) fn locate(&self, seconds: f64) -> Option<(usize, f64)> {
        if !seconds.is_finite() || seconds < 0.0 || seconds > self.duration {
            return None;
        }
        let segment = self
            .segments
            .iter()
            .find(|segment| seconds < segment.start + segment.duration)
            .or_else(|| self.segments.last())?;
        Some((
            segment.index,
            (seconds - segment.start)
                .max(0.0)
                .min(segment.last_frame_seconds()),
        ))
    }

    pub(crate) fn step(
        &self,
        selected: usize,
        seconds: f64,
        forward: bool,
    ) -> Option<(usize, f64)> {
        if !seconds.is_finite() {
            return None;
        }
        let position = self
            .segments
            .iter()
            .position(|segment| segment.index == selected)?;
        let segment = &self.segments[position];
        let frame = ((seconds.max(0.0) * PROXY_FPS - 1e-7).ceil() / PROXY_FPS)
            .min(segment.last_frame_seconds());
        if forward && frame >= segment.last_frame_seconds() {
            return self
                .segments
                .get(position + 1)
                .map(|next| (next.index, 0.0))
                .or(Some((segment.index, segment.last_frame_seconds())));
        }
        if !forward && frame <= 0.0 {
            return position
                .checked_sub(1)
                .and_then(|index| self.segments.get(index))
                .map(|previous| (previous.index, previous.last_frame_seconds()))
                .or(Some((segment.index, 0.0)));
        }
        Some((
            segment.index,
            (frame
                + if forward {
                    1.0 / PROXY_FPS
                } else {
                    -1.0 / PROXY_FPS
                })
            .clamp(0.0, segment.last_frame_seconds()),
        ))
    }
}

impl AppModel {
    /// One source of truth for tree rendering, next/previous, and tape order.
    pub(crate) fn visible_media_indices(&self) -> Vec<usize> {
        let matching = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| self.item_matches_search(item));
        if self.preferences.file_view == FileView::Tree {
            MediaTree::from_paths(
                matching.map(|(index, item)| (index, item.relative_path.as_path())),
            )
            .file_indices()
        } else {
            matching.map(|(index, _)| index).collect()
        }
    }

    pub(crate) fn source_tape(&self) -> SourceTape {
        self.source_tape_for_visible(&self.visible_media_indices())
    }

    pub(crate) fn source_tape_for_visible(&self, visible: &[usize]) -> SourceTape {
        let mut tape = (*self.source_tape_definition(visible)).clone();
        if let Some(segment) = tape
            .segments
            .iter()
            .find(|segment| Some(segment.index) == self.selected)
            && self.preview_path.as_ref() == Some(&self.items[segment.index].absolute_path)
            && self.preview_seconds.is_finite()
        {
            tape.seconds = Some(segment.start + self.preview_seconds.clamp(0.0, segment.duration));
        }
        tape
    }

    fn source_tape_definition(&self, visible: &[usize]) -> Arc<SourceTape> {
        let mut cache = self.source_tape_cache.borrow_mut();
        // Validate exact inputs rather than relying on every mutation site to
        // invalidate a counter. Probes, tags/filters, rescans and moves remain
        // authoritative, while unchanged snapshots only compare borrowed data.
        if cache.as_ref().is_none_or(|cached| {
            cached.inputs.len() != visible.len()
                || !cached
                    .inputs
                    .iter()
                    .zip(visible)
                    .all(|(input, &index)| input.matches(index, &self.items[index]))
        }) {
            *cache = Some(CachedTape {
                inputs: visible
                    .iter()
                    .map(|&index| TapeInput::new(index, &self.items[index]))
                    .collect(),
                tape: Arc::new(self.build_source_tape(visible)),
            });
        }
        Arc::clone(&cache.as_ref().unwrap().tape)
    }

    fn build_source_tape(&self, visible: &[usize]) -> SourceTape {
        let mut tape = SourceTape {
            segments: Vec::new(),
            duration: 0.0,
            seconds: None,
            excluded_count: 0,
            revision: String::new(),
        };
        let mut hash = Sha256::new();
        hash.update(b"folder-source-tape-v1");
        for &index in visible {
            let item = &self.items[index];
            let duration = eligible_duration(item);
            let Some(duration) = duration else {
                tape.excluded_count += 1;
                continue;
            };
            let end = tape.duration + duration;
            if !end.is_finite() || end <= tape.duration {
                tape.excluded_count += 1;
                continue;
            }
            hash.update((index as u64).to_le_bytes());
            let source = item.absolute_path.as_os_str().as_encoded_bytes();
            hash.update((source.len() as u64).to_le_bytes());
            hash.update(source);
            hash.update(item.size.to_le_bytes());
            if let Some(time) = item.modified {
                // Preserve the sign: pre-epoch times are valid source identity,
                // distinct from missing timestamps and positive offsets.
                let (marker, modified) = match time.duration_since(std::time::UNIX_EPOCH) {
                    Ok(modified) => (1, modified),
                    Err(error) => (2, error.duration()),
                };
                hash.update([marker]);
                hash.update(modified.as_secs().to_le_bytes());
                hash.update(modified.subsec_nanos().to_le_bytes());
            } else {
                hash.update([0]);
            }
            hash.update(tape.duration.to_bits().to_le_bytes());
            hash.update(duration.to_bits().to_le_bytes());
            tape.segments.push(SourceTapeSegment {
                index,
                start: tape.duration,
                duration,
            });
            tape.duration = end;
        }
        tape.revision = hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        tape
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> AppModel {
        AppModel {
            items: ["z.mp4", "a/clip.mp4", "still.jpg"]
                .into_iter()
                .enumerate()
                .map(|(index, path)| folder::MediaItem {
                    relative_path: path.into(),
                    absolute_path: std::path::Path::new("project").join(path),
                    media_type: if index < 2 {
                        folder::MediaType::Video
                    } else {
                        folder::MediaType::Image
                    },
                    status: folder::MediaStatus::Ready,
                    size: 10,
                    modified: None,
                    probe_error: None,
                    metadata: (index < 2).then_some(folder::MediaMetadata {
                        duration_seconds: Some(index as f64 + 2.0),
                        frame_rate: None,
                        width: Some(4),
                        height: Some(4),
                        video_codec: Some("h264".into()),
                        audio_codec: None,
                        has_audio: false,
                        capture_time: None,
                    }),
                })
                .collect(),
            ..AppModel::default()
        }
    }

    fn definition(model: &AppModel) -> Arc<SourceTape> {
        model.source_tape_definition(&model.visible_media_indices())
    }

    #[test]
    fn source_tape_cache_reuses_definition_while_playhead_moves_and_tracks_filter_order() {
        let mut model = model();
        let first = definition(&model);
        assert_eq!(
            first.segments.iter().map(|s| s.index).collect::<Vec<_>>(),
            [1, 0]
        );
        model.selected = Some(1);
        model.preview_path = Some(model.items[1].absolute_path.clone());
        model.preview_seconds = 0.5;
        assert_eq!(model.source_tape().seconds, Some(0.5));
        model.selected = Some(0);
        model.preview_path = Some(model.items[0].absolute_path.clone());
        model.preview_seconds = 1.0;
        assert_eq!(model.source_tape().seconds, Some(4.0));
        assert!(
            Arc::ptr_eq(&first, &definition(&model)),
            "playback ticks must reuse the hashed definition"
        );

        model.preferences.file_view = FileView::List;
        let list = definition(&model);
        assert!(!Arc::ptr_eq(&first, &list));
        assert_ne!(first.revision, list.revision);
        assert_eq!(model.source_tape().seconds, Some(1.0));
        model.query = "z.mp4".into();
        let filtered = definition(&model);
        assert_eq!(filtered.segments.len(), 1);
        assert_eq!(filtered.segments[0].index, 0);
        assert_eq!(filtered.excluded_count, 0);
        model.query = "review label".into();
        assert!(model.source_tape().segments.is_empty());
        model
            .tags
            .display_labels
            .insert("a/clip.mp4".into(), "review label".into());
        assert_eq!(model.source_tape().segments[0].index, 1);
    }

    #[test]
    fn source_tape_revision_distinguishes_pre_epoch_modification_times() {
        use std::time::{Duration, UNIX_EPOCH};

        let mut model = model();
        let mut revisions = Vec::new();
        // Millisecond differences remain distinct on Windows, whose SystemTime
        // has 100 ns precision, while still exercising subsecond revision data.
        for modified in [
            None,
            Some(UNIX_EPOCH),
            Some(UNIX_EPOCH + Duration::from_millis(1001)),
            Some(UNIX_EPOCH - Duration::from_millis(1001)),
            Some(UNIX_EPOCH - Duration::from_millis(1002)),
            Some(UNIX_EPOCH - Duration::from_millis(2001)),
        ] {
            model.items[0].modified = modified;
            let tape = definition(&model);
            assert!(
                !revisions.contains(&tape.revision),
                "modification time {modified:?} reused another source revision"
            );
            revisions.push(tape.revision.clone());
            assert!(Arc::ptr_eq(&tape, &definition(&model)));
        }
    }

    #[test]
    fn source_tape_cache_invalidates_source_identity_duration_and_eligibility() {
        let mut model = model();
        let mut previous = definition(&model);
        for mutation in 0..5 {
            let item = &mut model.items[0];
            match mutation {
                0 => item.absolute_path = std::path::Path::new("project").join("replacement.mp4"),
                1 => item.size += 1,
                2 => {
                    item.modified = Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1))
                }
                3 => item.metadata.as_mut().unwrap().duration_seconds = Some(4.0),
                _ => item.metadata.as_mut().unwrap().duration_seconds = Some(f64::NAN),
            }
            let next = definition(&model);
            assert!(!Arc::ptr_eq(&previous, &next));
            assert_ne!(previous.revision, next.revision);
            previous = next;
        }
        assert_eq!(previous.excluded_count, 2);
        assert!(
            Arc::ptr_eq(&previous, &definition(&model)),
            "invalid durations must not invalidate every tick"
        );
        model.items[0].metadata.as_mut().unwrap().duration_seconds = Some(2.0);
        let restored = model.source_tape();
        assert_eq!(restored.segments.len(), 2);
        assert_eq!(restored.excluded_count, 1);
    }
}
