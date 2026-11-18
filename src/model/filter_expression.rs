use super::FilterCriteria;
use folder::MediaItem;
use folder::tagging::TagStore;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum FilterExpression {
    Filter { filters: FilterCriteria },
    Not { expr: Box<FilterExpression> },
    And { children: Vec<FilterExpression> },
    Or { children: Vec<FilterExpression> },
}

impl FilterExpression {
    pub(crate) fn validate(&self) -> Result<(), String> {
        let mut pending = vec![(self, 1)];
        let mut nodes = 0;
        while let Some((expression, depth)) = pending.pop() {
            nodes += 1;
            if nodes > 64 || depth > 8 {
                return Err("搜索表达式最多包含 64 个节点和 8 层嵌套".into());
            }
            match expression {
                Self::Filter { filters } => {
                    filters.validate()?;
                    let from = filters.date_from.trim();
                    let to = filters.date_to.trim();
                    if (!from.is_empty() && !folder::file_ops::is_valid_manual_date(from))
                        || (!to.is_empty() && !folder::file_ops::is_valid_manual_date(to))
                        || (!from.is_empty() && !to.is_empty() && from > to)
                    {
                        return Err("搜索表达式中的日期范围无效".into());
                    }
                }
                Self::Not { expr } => pending.push((expr, depth + 1)),
                Self::And { children } | Self::Or { children } => {
                    if children.len() < 2 {
                        return Err("AND 和 OR 至少需要两个搜索条件".into());
                    }
                    if nodes + pending.len() + children.len() > 64 {
                        return Err("搜索表达式最多包含 64 个节点和 8 层嵌套".into());
                    }
                    pending.extend(children.iter().map(|child| (child, depth + 1)));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn matches(&self, item: &MediaItem, tags: &TagStore) -> bool {
        match self {
            Self::Filter { filters } => filters.matches(item, tags),
            Self::Not { expr } => !expr.matches(item, tags),
            Self::And { children } => children.iter().all(|child| child.matches(item, tags)),
            Self::Or { children } => children.iter().any(|child| child.matches(item, tags)),
        }
    }

    pub(crate) fn normalized(&self) -> Self {
        match self {
            Self::Filter { filters } => Self::Filter {
                filters: filters.normalized(),
            },
            Self::Not { expr } => Self::Not {
                expr: Box::new(expr.normalized()),
            },
            Self::And { children } => Self::And {
                children: children.iter().map(Self::normalized).collect(),
            },
            Self::Or { children } => Self::Or {
                children: children.iter().map(Self::normalized).collect(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AppModel, empty_rule};
    use folder::preferences::FileView;
    use folder::tagging::{TagMark, TagTree};
    use folder::{MediaMetadata, MediaStatus, MediaType};
    use serde_json::{Value, json};
    use std::path::PathBuf;

    fn expression(value: Value) -> FilterExpression {
        serde_json::from_value(value).unwrap()
    }
    fn leaf(criteria: Value) -> Value {
        json!({"op":"filter", "filters":criteria})
    }
    fn fixture() -> AppModel {
        let mut model = AppModel::default();
        model.preferences.file_view = FileView::List;
        for (name, media_type, duration, frame_rate) in [
            ("forest.mp4", MediaType::Video, Some(10.0), Some(24.0)),
            ("city.mp4", MediaType::Video, Some(90.0), Some(60.0)),
            ("photo.jpg", MediaType::Image, None, None),
            ("unknown-duration.mp4", MediaType::Video, None, None),
            ("unknown.bin", MediaType::Unknown, None, None),
        ] {
            model.items.push(MediaItem {
                relative_path: name.into(),
                absolute_path: PathBuf::from("/fixture").join(name),
                media_type,
                status: MediaStatus::Ready,
                size: 1,
                modified: None,
                probe_error: None,
                metadata: duration.map(|duration| MediaMetadata {
                    duration_seconds: Some(duration),
                    width: Some(1920),
                    height: Some(1080),
                    frame_rate,
                    video_codec: Some("h264".into()),
                    audio_codec: None,
                    has_audio: false,
                    capture_time: None,
                }),
            });
        }
        for (id, name, tree, parent) in [
            (1, "Nature", TagTree::Category, None),
            (2, "Forest", TagTree::Category, Some(1)),
            (3, "Wide", TagTree::Shot, None),
            (4, "City", TagTree::Category, None),
        ] {
            let mut rule = empty_rule(tree, parent);
            rule.id = id;
            rule.name = name.into();
            model.tags.rules.push(rule);
        }
        model.tags.marks.insert(
            "forest.mp4".into(),
            TagMark {
                category: vec![1, 2],
                shot: vec![3],
                ..TagMark::default()
            },
        );
        model.tags.marks.insert(
            "city.mp4".into(),
            TagMark {
                category: vec![4],
                shot: vec![],
                ..TagMark::default()
            },
        );
        model
            .tags
            .manual_dates
            .insert("photo.jpg".into(), "20260102".into());
        model
    }

    #[test]
    fn filter_expression_combines_tag_trees_and_retains_legacy_literal_search() {
        let mut model = fixture();
        model.filter_expression = Some(expression(
            json!({"op":"and", "children":[leaf(json!({"tagQuery":"NAT"})), leaf(json!({"tagQuery":"wide"}))]}),
        ));
        assert_eq!(model.visible_media_indices(), vec![0]);
        model.filter_expression = Some(expression(
            json!({"op":"or", "children":[leaf(json!({"tagQuery":"forest"})), leaf(json!({"tagQuery":"city"}))]}),
        ));
        assert_eq!(model.visible_media_indices(), vec![0, 1]);
        model.filter_expression = Some(expression(
            json!({"op":"not", "expr":leaf(json!({"tagQuery":"missing"}))}),
        ));
        assert_eq!(model.visible_media_indices(), vec![0, 1, 2, 3, 4]);
        model.filter_expression = None;
        model.tag_query = "Nature AND Wide".into();
        assert!(
            model.visible_media_indices().is_empty(),
            "legacy tagQuery remains one literal substring"
        );
    }

    #[test]
    fn filter_expression_groups_any_criteria_and_negates_missing_metadata_normally() {
        let mut model = fixture();
        model.filter_expression = Some(expression(json!({"op":"and", "children":[
            {"op":"or", "children":[leaf(json!({"advanced":{"durationMin":60}})), leaf(json!({"advanced":{"mediaType":"image"}}))]},
            {"op":"not", "expr":leaf(json!({"tagQuery":"wide"}))}
        ]})));
        assert_eq!(model.visible_media_indices(), vec![1, 2]);
        let tape = model.source_tape();
        assert_eq!(tape.segments.len(), 1);
        assert_eq!(tape.segments[0].index, 1);
        assert_eq!(tape.excluded_count, 1);
        model.filter_expression = Some(expression(
            json!({"op":"not", "expr":leaf(json!({"advanced":{"frameRateMin":30,"frameRateMinExclusive":true}}))}),
        ));
        assert_eq!(
            model.visible_media_indices(),
            vec![0, 2, 3, 4],
            "NOT includes all entries whose positive FPS predicate fails"
        );
        assert_ne!(model.source_tape().revision, tape.revision);
        model.filter_expression = Some(expression(leaf(
            json!({"query":"photo","dateFrom":"20260102","dateTo":"20260102","advanced":{"mediaType":"image"}}),
        )));
        assert_eq!(model.visible_media_indices(), vec![2]);
        model.filter_expression = Some(expression(leaf(
            json!({"query":"photo","dateFrom":"20260103","advanced":{"mediaType":"image"}}),
        )));
        assert!(
            model.visible_media_indices().is_empty(),
            "criteria inside each leaf remain ANDed"
        );
    }

    #[test]
    fn filter_expression_negation_includes_unknown_media_without_changing_legacy_defaults() {
        let mut model = fixture();
        assert_eq!(model.visible_media_indices(), vec![0, 1, 2, 3]);
        let fps = leaf(json!({"advanced":{"frameRateMin":24,"frameRateMax":24}}));
        model.filter_expression = Some(expression(fps.clone()));
        assert_eq!(model.visible_media_indices(), vec![0]);
        model.filter_expression = Some(expression(json!({"op":"not", "expr":fps})));
        assert_eq!(model.visible_media_indices(), vec![1, 2, 3, 4]);
        model.filter_expression = Some(expression(json!({"op":"and", "children":[
            {"op":"not", "expr":leaf(json!({"advanced":{"mediaType":"video"}}))},
            leaf(json!({"query":"unknown"}))
        ]})));
        assert_eq!(model.visible_media_indices(), vec![4]);
        assert!(model.source_tape().segments.is_empty());
        assert_eq!(model.source_tape().excluded_count, 1);
        model.filter_expression = None;
        assert_eq!(model.visible_media_indices(), vec![0, 1, 2, 3]);
    }

    #[test]
    fn filter_expression_validation_bounds_all_nodes_depth_and_leaf_values() {
        let simple = expression(leaf(json!({"tagQuery":"nature"})));
        let mut nested = simple.clone();
        for _ in 0..7 {
            nested = FilterExpression::Not {
                expr: Box::new(nested),
            };
        }
        assert!(nested.validate().is_ok(), "eight node levels are accepted");
        assert!(
            FilterExpression::Not {
                expr: Box::new(nested)
            }
            .validate()
            .is_err()
        );
        assert!(
            FilterExpression::Or {
                children: vec![simple.clone(); 63]
            }
            .validate()
            .is_ok()
        );
        assert!(
            FilterExpression::Or {
                children: vec![simple.clone(); 64]
            }
            .validate()
            .is_err()
        );
        for children in [vec![], vec![simple.clone()]] {
            assert!(
                FilterExpression::And {
                    children: children.clone()
                }
                .validate()
                .is_err()
            );
            assert!(FilterExpression::Or { children }.validate().is_err());
        }
        for criteria in [
            json!({"query":"x".repeat(2049)}),
            json!({"tagQuery":"字".repeat(683)}),
            json!({"advanced":{"durationMin":2,"durationMax":1}}),
            json!({"advanced":{"frameRateMinExclusive":true}}),
        ] {
            assert!(expression(leaf(criteria)).validate().is_err());
        }
        assert!(
            expression(leaf(json!({"tagQuery":"x".repeat(2048)})))
                .validate()
                .is_ok()
        );
    }

    #[test]
    fn filter_expression_revision_tracks_normalized_leaves_and_boolean_structure() {
        let mut model = fixture();
        let original = model.filter_revision();
        model.filter_expression = Some(expression(leaf(
            json!({"tagQuery":" Nature ","advanced":{"videoCodec":" H264 "}}),
        )));
        let revision = model.filter_revision();
        assert_ne!(revision, original);
        model.filter_expression = Some(expression(leaf(
            json!({"tagQuery":"nature","advanced":{"videoCodec":"h264"}}),
        )));
        assert_eq!(model.filter_revision(), revision);
        model.filter_expression = Some(FilterExpression::Not {
            expr: Box::new(model.filter_expression.take().unwrap()),
        });
        assert_ne!(model.filter_revision(), revision);
    }
}
