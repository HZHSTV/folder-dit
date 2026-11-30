use folder::tagging::TagStore;
use folder::{MediaItem, MediaType};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(crate) const STALE_MAP_SEARCH: &str = "视频地图已更新，请等待界面刷新后重试";

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FilterCriteria {
    pub(crate) query: String,
    pub(crate) tag_query: String,
    pub(crate) date_from: String,
    pub(crate) date_to: String,
    pub(crate) advanced: AdvancedFilters,
}

impl FilterCriteria {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.query.len() > 2048
            || self.tag_query.len() > 2048
            || self.date_from.len() > 8
            || self.date_to.len() > 8
        {
            return Err("搜索条件过长".into());
        }
        self.advanced.validate()
    }

    pub(crate) fn validate_with_expression(
        &self,
        expression: Option<&super::FilterExpression>,
    ) -> Result<(), String> {
        self.validate()?;
        if let Some(expression) = expression {
            if *self != Self::default() {
                return Err("使用搜索表达式时，普通筛选条件必须为空".into());
            }
            expression.validate()?;
        }
        Ok(())
    }

    pub(crate) fn matches(&self, item: &MediaItem, tags: &TagStore) -> bool {
        matches_criteria(
            item,
            tags,
            &self.query,
            &self.tag_query,
            &self.date_from,
            &self.date_to,
            &self.advanced,
        )
    }

    pub(crate) fn normalized(&self) -> Self {
        let mut result = self.clone();
        result.query = self.query.trim().to_lowercase();
        result.tag_query = self.tag_query.trim().to_lowercase();
        result.date_from = self.date_from.trim().into();
        result.date_to = self.date_to.trim().into();
        result.advanced.video_codec = self.advanced.video_codec.trim().to_ascii_lowercase();
        for value in [
            &mut result.advanced.duration_min,
            &mut result.advanced.duration_max,
            &mut result.advanced.frame_rate_min,
            &mut result.advanced.frame_rate_max,
        ] {
            if value.is_some_and(|value| value == 0.0) {
                *value = Some(0.0);
            }
        }
        result
    }
}

pub(super) fn matches_criteria(
    item: &MediaItem,
    tags: &TagStore,
    query: &str,
    tag_query: &str,
    date_from: &str,
    date_to: &str,
    advanced: &AdvancedFilters,
) -> bool {
    let query = query.trim().to_lowercase();
    let tag_query = tag_query.trim().to_lowercase();
    let file_match = query.is_empty()
        || item
            .relative_path
            .to_string_lossy()
            .to_lowercase()
            .contains(&query)
        || tags
            .display_label(&item.relative_path)
            .is_some_and(|label| label.to_lowercase().contains(&query));
    let tag_match = tag_query.is_empty()
        || tags.marks.get(&item.relative_path).is_some_and(|mark| {
            mark.paths()
                .into_iter()
                .flat_map(|(_, ids)| tags.path_names(ids))
                .any(|name| name.to_lowercase().contains(&tag_query))
        });
    if !file_match || !tag_match || !advanced.matches(item, tags) {
        return false;
    }
    let date_from = date_from.trim();
    let date_to = date_to.trim();
    if (!date_from.is_empty() && !folder::file_ops::is_valid_manual_date(date_from))
        || (!date_to.is_empty() && !folder::file_ops::is_valid_manual_date(date_to))
        || (!date_from.is_empty() && !date_to.is_empty() && date_from > date_to)
    {
        return false;
    }
    if date_from.is_empty() && date_to.is_empty() {
        return true;
    }
    let Some(date) = item
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.capture_time.as_deref())
        .and_then(folder::file_ops::media_date_from_capture_time)
        .or_else(|| {
            item.modified
                .and_then(folder::file_ops::media_date_from_modified)
        })
        .or_else(|| tags.manual_dates.get(&item.relative_path).cloned())
    else {
        return false;
    };
    (date_from.is_empty() || date.as_str() >= date_from)
        && (date_to.is_empty() || date.as_str() <= date_to)
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FilterMediaType {
    #[default]
    All,
    Video,
    Image,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FilterResolution {
    #[default]
    All,
    Sd,
    Hd,
    FullHd,
    Uhd,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FilterAudio {
    #[default]
    All,
    With,
    Without,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FilterClassification {
    #[default]
    All,
    Marked,
    Unmarked,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AdvancedFilters {
    pub(crate) media_type: FilterMediaType,
    pub(crate) duration_min: Option<f64>,
    pub(crate) duration_max: Option<f64>,
    pub(crate) duration_min_exclusive: bool,
    pub(crate) duration_max_exclusive: bool,
    pub(crate) resolution: FilterResolution,
    pub(crate) frame_rate_min: Option<f64>,
    pub(crate) frame_rate_max: Option<f64>,
    pub(crate) frame_rate_min_exclusive: bool,
    pub(crate) frame_rate_max_exclusive: bool,
    pub(crate) video_codec: String,
    pub(crate) audio: FilterAudio,
    pub(crate) classification: FilterClassification,
}

fn valid_range(
    minimum: Option<f64>,
    maximum: Option<f64>,
    minimum_exclusive: bool,
    maximum_exclusive: bool,
) -> bool {
    (!minimum_exclusive || minimum.is_some())
        && (!maximum_exclusive || maximum.is_some())
        && minimum
            .into_iter()
            .chain(maximum)
            .all(|value| value.is_finite() && value >= 0.0)
        && minimum.zip(maximum).is_none_or(|(minimum, maximum)| {
            minimum < maximum || (minimum == maximum && !minimum_exclusive && !maximum_exclusive)
        })
}

fn in_range(
    value: Option<f64>,
    minimum: Option<f64>,
    maximum: Option<f64>,
    minimum_exclusive: bool,
    maximum_exclusive: bool,
    positive: bool,
) -> bool {
    if minimum.is_none() && maximum.is_none() {
        return true;
    }
    value.is_some_and(|value| {
        value.is_finite()
            && value >= 0.0
            && (!positive || value > 0.0)
            && minimum
                .is_none_or(|minimum| value > minimum || (!minimum_exclusive && value == minimum))
            && maximum
                .is_none_or(|maximum| value < maximum || (!maximum_exclusive && value == maximum))
    })
}

impl AdvancedFilters {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if !valid_range(
            self.duration_min,
            self.duration_max,
            self.duration_min_exclusive,
            self.duration_max_exclusive,
        ) {
            return Err("时长筛选范围必须为非负数，且最小值不能大于最大值".into());
        }
        if !valid_range(
            self.frame_rate_min,
            self.frame_rate_max,
            self.frame_rate_min_exclusive,
            self.frame_rate_max_exclusive,
        ) {
            return Err("帧率筛选范围必须为非负数，且最小值不能大于最大值".into());
        }
        if self.video_codec.chars().count() > 128 {
            return Err("视频编码筛选条件过长".into());
        }
        Ok(())
    }

    pub(crate) fn matches(&self, item: &MediaItem, tags: &TagStore) -> bool {
        if match self.media_type {
            FilterMediaType::All => false,
            FilterMediaType::Video => item.media_type != MediaType::Video,
            FilterMediaType::Image => item.media_type != MediaType::Image,
        } {
            return false;
        }
        let video_criterion = self.duration_min.is_some()
            || self.duration_max.is_some()
            || self.frame_rate_min.is_some()
            || self.frame_rate_max.is_some()
            || !self.video_codec.trim().is_empty()
            || self.audio != FilterAudio::All;
        if video_criterion && item.media_type != MediaType::Video {
            return false;
        }
        let metadata = item.metadata.as_ref();
        if !in_range(
            metadata.and_then(|data| data.duration_seconds),
            self.duration_min,
            self.duration_max,
            self.duration_min_exclusive,
            self.duration_max_exclusive,
            false,
        ) || !in_range(
            metadata.and_then(|data| data.frame_rate),
            self.frame_rate_min,
            self.frame_rate_max,
            self.frame_rate_min_exclusive,
            self.frame_rate_max_exclusive,
            true,
        ) {
            return false;
        }
        if self.resolution != FilterResolution::All {
            let Some(edge) = metadata
                .and_then(|data| data.width.zip(data.height))
                .filter(|(width, height)| *width > 0 && *height > 0)
                .map(|(width, height)| width.min(height))
            else {
                return false;
            };
            let resolution = match edge {
                0..720 => FilterResolution::Sd,
                720..1080 => FilterResolution::Hd,
                1080..2160 => FilterResolution::FullHd,
                _ => FilterResolution::Uhd,
            };
            if resolution != self.resolution {
                return false;
            }
        }
        let codec = self.video_codec.trim();
        if !codec.is_empty()
            && !metadata
                .and_then(|data| data.video_codec.as_deref())
                .is_some_and(|value| value.eq_ignore_ascii_case(codec))
        {
            return false;
        }
        let audio = metadata.map(|data| data.has_audio);
        if match self.audio {
            FilterAudio::All => false,
            FilterAudio::With => audio != Some(true),
            FilterAudio::Without => audio != Some(false),
        } {
            return false;
        }
        let marked = tags
            .marks
            .get(&item.relative_path)
            .is_some_and(|mark| !mark.category.is_empty());
        match self.classification {
            FilterClassification::All => true,
            FilterClassification::Marked => marked,
            FilterClassification::Unmarked => !marked,
        }
    }
}

impl super::AppModel {
    /// Draft guards use semantic filter values, independently of playback and
    /// unrelated collaboration commands. Filenames and tag data remain untouched.
    pub(crate) fn filter_revision(&self) -> String {
        let criteria = FilterCriteria {
            query: self.query.clone(),
            tag_query: self.tag_query.clone(),
            date_from: self.date_from_query.clone(),
            date_to: self.date_to_query.clone(),
            advanced: self.advanced_filters.clone(),
        };
        let bytes = serde_json::to_vec(&serde_json::json!({
            "criteria": criteria.normalized(),
            "expression": self.filter_expression.as_ref().map(super::FilterExpression::normalized),
        }))
        .expect("filter values are serializable");
        Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AppModel, empty_rule};
    use folder::preferences::FileView;
    use folder::tagging::{TagMark, TagTree};
    use folder::{MediaMetadata, MediaStatus};
    use std::path::PathBuf;

    fn video(path: &str) -> MediaItem {
        MediaItem {
            relative_path: path.into(),
            absolute_path: PathBuf::from("/fixture").join(path),
            media_type: MediaType::Video,
            status: MediaStatus::Ready,
            size: 1,
            modified: None,
            probe_error: None,
            metadata: Some(MediaMetadata {
                duration_seconds: Some(10.0),
                width: Some(1920),
                height: Some(1080),
                frame_rate: Some(23.976),
                video_codec: Some("h264".into()),
                audio_codec: None,
                has_audio: false,
                capture_time: None,
            }),
        }
    }

    #[test]
    fn advanced_filters_resolution_uses_short_edge_and_requires_both_dimensions() {
        let mut item = video("portrait.mp4");
        for (edge, expected) in [
            (719, FilterResolution::Sd),
            (720, FilterResolution::Hd),
            (1079, FilterResolution::Hd),
            (1080, FilterResolution::FullHd),
            (2159, FilterResolution::FullHd),
            (2160, FilterResolution::Uhd),
        ] {
            for (width, height) in [(edge, 4096), (4096, edge)] {
                item.metadata.as_mut().unwrap().width = Some(width);
                item.metadata.as_mut().unwrap().height = Some(height);
                for resolution in [
                    FilterResolution::Sd,
                    FilterResolution::Hd,
                    FilterResolution::FullHd,
                    FilterResolution::Uhd,
                ] {
                    let filter = AdvancedFilters {
                        resolution,
                        ..Default::default()
                    };
                    assert_eq!(
                        filter.matches(&item, &TagStore::default()),
                        resolution == expected
                    );
                }
            }
        }
        let filter = AdvancedFilters {
            resolution: FilterResolution::Sd,
            ..Default::default()
        };
        for width in [None, Some(0)] {
            item.metadata.as_mut().unwrap().width = width;
            item.metadata.as_mut().unwrap().height = Some(100);
            assert!(!filter.matches(&item, &TagStore::default()));
        }
        item.media_type = MediaType::Image;
        item.metadata.as_mut().unwrap().width = Some(100);
        assert!(filter.matches(&item, &TagStore::default()));
    }

    #[test]
    fn advanced_filters_ranges_are_inclusive_and_unknown_metadata_is_not_zero() {
        let mut item = video("range.mp4");
        let filter = AdvancedFilters {
            duration_min: Some(10.0),
            duration_max: Some(10.0),
            frame_rate_min: Some(23.976),
            frame_rate_max: Some(23.976),
            ..Default::default()
        };
        assert!(filter.matches(&item, &TagStore::default()));
        for invalid in [
            None,
            Some(9.999),
            Some(10.001),
            Some(-1.0),
            Some(f64::NAN),
            Some(f64::INFINITY),
        ] {
            item.metadata.as_mut().unwrap().duration_seconds = invalid;
            assert!(!filter.matches(&item, &TagStore::default()));
        }
        item.metadata.as_mut().unwrap().duration_seconds = Some(10.0);
        for invalid in [
            None,
            Some(23.975),
            Some(23.977),
            Some(0.0),
            Some(f64::NAN),
            Some(f64::INFINITY),
        ] {
            item.metadata.as_mut().unwrap().frame_rate = invalid;
            assert!(!filter.matches(&item, &TagStore::default()));
        }
        item.metadata = None;
        assert!(AdvancedFilters::default().matches(&item, &TagStore::default()));
        assert!(
            !AdvancedFilters {
                duration_min: Some(0.0),
                ..Default::default()
            }
            .matches(&item, &TagStore::default())
        );
        assert!(
            !AdvancedFilters {
                frame_rate_min: Some(0.0),
                ..Default::default()
            }
            .matches(&item, &TagStore::default())
        );
    }

    #[test]
    fn advanced_filters_strict_bounds_exclude_endpoints_without_epsilon_adjustments() {
        let cases = [
            (
                serde_json::json!({"durationMin":10,"durationMinExclusive":true}),
                10.0,
                10.001,
                false,
            ),
            (
                serde_json::json!({"durationMax":10,"durationMaxExclusive":true}),
                10.0,
                9.999,
                false,
            ),
            (
                serde_json::json!({"frameRateMin":23.976,"frameRateMinExclusive":true}),
                23.976,
                23.977,
                true,
            ),
            (
                serde_json::json!({"frameRateMax":23.976,"frameRateMaxExclusive":true}),
                23.976,
                23.975,
                true,
            ),
        ];
        for (wire, boundary, inside, fps) in cases {
            let filter: AdvancedFilters = serde_json::from_value(wire).unwrap();
            assert!(filter.validate().is_ok());
            let mut item = video("strict.mp4");
            let set_value = |item: &mut MediaItem, value| {
                let metadata = item.metadata.as_mut().unwrap();
                if fps {
                    metadata.frame_rate = Some(value);
                } else {
                    metadata.duration_seconds = Some(value);
                }
            };
            set_value(&mut item, boundary);
            assert!(!filter.matches(&item, &TagStore::default()));
            set_value(&mut item, inside);
            assert!(filter.matches(&item, &TagStore::default()));
            set_value(&mut item, boundary + (boundary - inside));
            assert!(!filter.matches(&item, &TagStore::default()));
        }
        let inclusive: AdvancedFilters = serde_json::from_value(serde_json::json!({"durationMin":10,"durationMax":10,"frameRateMin":23.976,"frameRateMax":23.976})).unwrap();
        assert!(inclusive.validate().is_ok());
        assert!(inclusive.matches(&video("inclusive.mp4"), &TagStore::default()));
    }

    #[test]
    fn advanced_filters_strict_bounds_require_bounds_and_reject_empty_ranges() {
        for field in [
            "durationMinExclusive",
            "durationMaxExclusive",
            "frameRateMinExclusive",
            "frameRateMaxExclusive",
        ] {
            let missing: AdvancedFilters =
                serde_json::from_value(serde_json::json!({field:true})).unwrap();
            assert!(missing.validate().is_err(), "missing bound for {field}");
            let empty: AdvancedFilters = serde_json::from_value(serde_json::json!({"durationMin":10,"durationMax":10,"frameRateMin":24,"frameRateMax":24,field:true})).unwrap();
            assert!(empty.validate().is_err(), "empty range for {field}");
        }
        let mut model = AppModel {
            advanced_filters: AdvancedFilters {
                duration_min: Some(10.0),
                ..Default::default()
            },
            ..Default::default()
        };
        let inclusive_revision = model.filter_revision();
        model.advanced_filters.duration_min_exclusive = true;
        assert_ne!(model.filter_revision(), inclusive_revision);
    }

    #[test]
    fn advanced_filters_video_properties_exclude_images_even_with_probe_values() {
        let mut item = video("still.jpg");
        item.media_type = MediaType::Image;
        let filters = [
            AdvancedFilters {
                duration_min: Some(0.0),
                ..Default::default()
            },
            AdvancedFilters {
                duration_max: Some(99.0),
                ..Default::default()
            },
            AdvancedFilters {
                frame_rate_min: Some(0.0),
                ..Default::default()
            },
            AdvancedFilters {
                frame_rate_max: Some(60.0),
                ..Default::default()
            },
            AdvancedFilters {
                video_codec: "h264".into(),
                ..Default::default()
            },
            AdvancedFilters {
                audio: FilterAudio::Without,
                ..Default::default()
            },
        ];
        for filter in filters {
            assert!(!filter.matches(&item, &TagStore::default()));
        }
        assert!(
            AdvancedFilters {
                media_type: FilterMediaType::Image,
                ..Default::default()
            }
            .matches(&item, &TagStore::default())
        );
        assert!(
            !AdvancedFilters {
                media_type: FilterMediaType::Video,
                ..Default::default()
            }
            .matches(&item, &TagStore::default())
        );
    }

    #[test]
    fn advanced_filters_audio_codec_and_classification_keep_unknowns_distinct() {
        let mut item = video("audio.mp4");
        let mut filter = AdvancedFilters {
            audio: FilterAudio::Without,
            video_codec: " H264 ".into(),
            ..Default::default()
        };
        let mut tags = TagStore::default();
        assert!(filter.matches(&item, &tags));
        filter.video_codec = "h26".into();
        assert!(!filter.matches(&item, &tags));
        filter.video_codec.clear();
        item.metadata.as_mut().unwrap().has_audio = true;
        assert!(!filter.matches(&item, &tags));
        filter.audio = FilterAudio::With;
        assert!(filter.matches(&item, &tags));
        item.metadata = None;
        for audio in [FilterAudio::With, FilterAudio::Without] {
            filter.audio = audio;
            assert!(!filter.matches(&item, &tags));
        }
        filter.audio = FilterAudio::All;
        filter.classification = FilterClassification::Unmarked;
        assert!(filter.matches(&item, &tags));
        tags.marks.insert(
            item.relative_path.clone(),
            TagMark {
                category: vec![],
                shot: vec![2],
                ..TagMark::default()
            },
        );
        assert!(
            filter.matches(&item, &tags),
            "shot-only marks are not category assignments"
        );
        filter.classification = FilterClassification::Marked;
        assert!(!filter.matches(&item, &tags));
        tags.marks
            .get_mut(&item.relative_path)
            .unwrap()
            .category
            .push(1);
        assert!(filter.matches(&item, &tags));
    }

    #[test]
    fn advanced_filters_and_text_queries_narrow_tree_and_tape_without_reindexing() {
        let mut model = AppModel {
            items: vec![
                video("z/forest.mp4"),
                video("a/forest.mp4"),
                video("a/city.mp4"),
            ],
            ..Default::default()
        };
        let mut rule = empty_rule(TagTree::Category, None);
        rule.id = 1;
        rule.name = "Nature".into();
        model.tags.rules.push(rule);
        for index in [0, 2] {
            model.tags.marks.insert(
                model.items[index].relative_path.clone(),
                TagMark {
                    category: vec![1],
                    shot: vec![],
                    ..TagMark::default()
                },
            );
        }
        let unfiltered = model.source_tape();
        assert_eq!(model.visible_media_indices(), vec![1, 2, 0]);
        model.query = "forest".into();
        model.tag_query = "nature".into();
        assert_eq!(
            model.visible_media_indices(),
            vec![0],
            "file and tag queries must both match"
        );
        let filtered = model.source_tape();
        assert_eq!(filtered.segments.len(), 1);
        assert_eq!(filtered.segments[0].index, 0);
        assert_ne!(filtered.revision, unfiltered.revision);
        model.advanced_filters.duration_min = Some(11.0);
        assert!(
            model.visible_media_indices().is_empty(),
            "advanced criteria apply with empty date fields"
        );
        model.query.clear();
        model.tag_query.clear();
        model.advanced_filters = AdvancedFilters::default();
        model.preferences.file_view = FileView::List;
        assert_eq!(model.visible_media_indices(), vec![0, 1, 2]);
    }

    #[test]
    fn advanced_filters_validate_ranges_and_hash_only_normalized_filter_values() {
        for value in [-1.0, f64::NAN, f64::INFINITY] {
            assert!(
                AdvancedFilters {
                    duration_min: Some(value),
                    ..Default::default()
                }
                .validate()
                .is_err()
            );
            assert!(
                AdvancedFilters {
                    frame_rate_max: Some(value),
                    ..Default::default()
                }
                .validate()
                .is_err()
            );
        }
        assert!(
            AdvancedFilters {
                duration_min: Some(5.0),
                duration_max: Some(4.0),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            AdvancedFilters {
                frame_rate_min: Some(30.0),
                frame_rate_max: Some(24.0),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            AdvancedFilters {
                video_codec: "字".repeat(128),
                ..Default::default()
            }
            .validate()
            .is_ok()
        );
        assert!(
            AdvancedFilters {
                video_codec: "字".repeat(129),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        let mut model = AppModel {
            query: " Forest ".into(),
            tag_query: " NATURE ".into(),
            advanced_filters: AdvancedFilters {
                video_codec: " H264 ".into(),
                duration_min: Some(-0.0),
                ..Default::default()
            },
            ..Default::default()
        };
        let revision = model.filter_revision();
        model.query = "forest".into();
        model.tag_query = "nature".into();
        model.advanced_filters.video_codec = "h264".into();
        model.advanced_filters.duration_min = Some(0.0);
        model.preview_seconds = 42.0;
        assert_eq!(model.filter_revision(), revision);
        model.advanced_filters.duration_max = Some(10.0);
        assert_ne!(model.filter_revision(), revision);
    }
}
