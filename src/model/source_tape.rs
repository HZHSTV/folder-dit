use super::AppModel;
use folder::media_tree::MediaTree;
use folder::preferences::FileView;
use folder::proxy::PROXY_FPS;
use serde::Serialize;
use sha2::{Digest, Sha256};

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
        let mut tape = SourceTape {
            segments: Vec::new(),
            duration: 0.0,
            seconds: None,
            excluded_count: 0,
            revision: String::new(),
        };
        let mut hash = Sha256::new();
        hash.update(b"folder-source-tape-v1");
        for index in self.visible_media_indices() {
            let item = &self.items[index];
            let duration = (item.media_type == folder::MediaType::Video)
                .then(|| {
                    item.metadata
                        .as_ref()
                        .and_then(|metadata| metadata.duration_seconds)
                })
                .flatten()
                .filter(|duration| {
                    duration.is_finite() && *duration > 0.0 && *duration <= u32::MAX as f64
                });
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
            let modified = item
                .modified
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok());
            hash.update([u8::from(modified.is_some())]);
            if let Some(modified) = modified {
                hash.update(modified.as_secs().to_le_bytes());
                hash.update(modified.subsec_nanos().to_le_bytes());
            }
            hash.update(tape.duration.to_bits().to_le_bytes());
            hash.update(duration.to_bits().to_le_bytes());
            if self.selected == Some(index)
                && self.preview_path.as_ref() == Some(&item.absolute_path)
                && self.preview_seconds.is_finite()
            {
                tape.seconds = Some(tape.duration + self.preview_seconds.clamp(0.0, duration));
            }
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
