//! Experimental, GUI-independent video graph and its ordered tree projections.
pub mod store;

use std::collections::{BTreeMap, BTreeSet, HashSet};

pub const MAX_DIMENSIONS: usize = 64;
pub const MAX_VALUES: usize = 64;
const MAX_TREE_NODES: usize = 2048;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DimensionValue {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dimension {
    pub id: String,
    pub name: String,
    pub values: Vec<DimensionValue>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Video {
    pub id: String,
    pub title: String,
    pub file_name: String,
    pub duration_seconds: i64,
    /// Zero, one, or several values in any user-defined dimension.
    pub assignments: BTreeMap<String, BTreeSet<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub revision: i64,
    pub dimensions: Vec<Dimension>,
    pub videos: Vec<Video>,
}

#[derive(Clone, Debug)]
pub enum Change {
    AddDimension {
        name: String,
    },
    AddValue {
        dimension: String,
        label: String,
    },
    Assign {
        video: String,
        dimension: String,
        value: String,
        assigned: bool,
    },
}

fn valid_label(label: &str) -> bool {
    !label.trim().is_empty() && label.len() <= 128 && !label.chars().any(char::is_control)
}

impl Snapshot {
    pub fn dimension(&self, id: &str) -> Option<&Dimension> {
        self.dimensions.iter().find(|dimension| dimension.id == id)
    }

    /// Validate a complete edit before persistence. Names are values, never schema identifiers.
    pub fn validate(&self, expected_revision: i64, change: &Change) -> Result<(), String> {
        if self.revision != expected_revision {
            return Err("The graph changed; retry using the current snapshot.".into());
        }
        match change {
            Change::AddDimension { name } => {
                if !valid_label(name) || self.dimensions.len() >= MAX_DIMENSIONS {
                    return Err(
                        "Use a nonempty name (up to 128 bytes); at most 64 dimensions.".into(),
                    );
                }
                if self
                    .dimensions
                    .iter()
                    .any(|d| d.name.to_lowercase() == name.trim().to_lowercase())
                {
                    return Err("A dimension with this name already exists.".into());
                }
            }
            Change::AddValue { dimension, label } => {
                let dimension = self.dimension(dimension).ok_or("Unknown dimension.")?;
                if !valid_label(label) || dimension.values.len() >= MAX_VALUES {
                    return Err(
                        "Use a nonempty value (up to 128 bytes); at most 64 values per dimension."
                            .into(),
                    );
                }
                if dimension
                    .values
                    .iter()
                    .any(|v| v.label.to_lowercase() == label.trim().to_lowercase())
                {
                    return Err("This value already exists in the dimension.".into());
                }
            }
            Change::Assign {
                video,
                dimension,
                value,
                ..
            } => {
                if !self.videos.iter().any(|v| v.id == *video) {
                    return Err("Unknown video.".into());
                }
                if !self
                    .dimension(dimension)
                    .is_some_and(|d| d.values.iter().any(|v| v.id == *value))
                {
                    return Err("This value does not belong to the dimension.".into());
                }
            }
        }
        Ok(())
    }

    /// Regroup the same media identities. Missing values are explicit branches;
    /// multi-valued assignments yield multiple references, never copied videos.
    pub fn tree(&self, order: &[String]) -> Result<MapNode, String> {
        self.project_tree(order, false, None)
    }

    pub fn project_tree(
        &self,
        order: &[String],
        hide_unlabeled: bool,
        search_matches: Option<&HashSet<String>>,
    ) -> Result<MapNode, String> {
        if order.iter().collect::<BTreeSet<_>>().len() != order.len()
            || order.iter().any(|id| self.dimension(id).is_none())
        {
            return Err("Choose different dimensions from this project.".into());
        }
        // An ungrouped dimension can still classify a video. Filter roots before
        // constructing branches so hidden videos consume no projection budget.
        let videos = self
            .videos
            .iter()
            .filter(|video| search_matches.is_none_or(|matches| matches.contains(&video.id)))
            .filter(|video| {
                !hide_unlabeled
                    || self.dimensions.iter().any(|dimension| {
                        video
                            .assignments
                            .get(&dimension.id)
                            .is_some_and(|values| !values.is_empty())
                    })
            })
            .collect::<Vec<_>>();
        let mut budget = MAX_TREE_NODES;
        self.branch("root".into(), NodeKind::Root, &videos, order, &mut budget)
    }

    fn branch(
        &self,
        key: String,
        kind: NodeKind,
        videos: &[&Video],
        order: &[String],
        budget: &mut usize,
    ) -> Result<MapNode, String> {
        *budget = budget
            .checked_sub(1)
            .ok_or("Too many branches; use fewer grouping dimensions.")?;
        let mut children = Vec::new();
        if let Some(id) = order.first() {
            let dimension = self.dimension(id).ok_or("Unknown dimension.")?;
            for value in dimension
                .values
                .iter()
                .map(Some)
                .chain(std::iter::once(None))
            {
                let matching = videos
                    .iter()
                    .copied()
                    .filter(|video| {
                        let assigned = video.assignments.get(id);
                        match value {
                            Some(value) => {
                                assigned.is_some_and(|values| values.contains(&value.id))
                            }
                            None => assigned.is_none_or(BTreeSet::is_empty),
                        }
                    })
                    .collect::<Vec<_>>();
                if matching.is_empty() {
                    continue;
                }
                let value_id = value.map(|v| v.id.as_str()).unwrap_or("~missing");
                children.push(self.branch(
                    format!("{key}/{id}/{value_id}"),
                    NodeKind::Group {
                        dimension: dimension.id.clone(),
                        value: value.map(|v| v.id.clone()),
                    },
                    &matching,
                    &order[1..],
                    budget,
                )?);
            }
        } else {
            for video in videos {
                *budget = budget
                    .checked_sub(1)
                    .ok_or("Too many branches; use fewer grouping dimensions.")?;
                children.push(MapNode {
                    key: format!("{key}/{}", video.id),
                    kind: NodeKind::Video(video.id.clone()),
                    count: 1,
                    children: Vec::new(),
                });
            }
        }
        Ok(MapNode {
            key,
            kind,
            count: videos.iter().map(|v| &v.id).collect::<BTreeSet<_>>().len(),
            children,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Root,
    Group {
        dimension: String,
        value: Option<String>,
    },
    Video(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapNode {
    pub key: String,
    pub kind: NodeKind,
    pub count: usize,
    pub children: Vec<MapNode>,
}

/// Metadata fixtures only: the names intentionally do not refer to real files.
pub fn sports_meeting() -> Snapshot {
    let dimensions = [
        (
            "day",
            "Day",
            vec![("day1", "Day 1"), ("day2", "Day 2"), ("day3", "Day 3")],
        ),
        (
            "sport",
            "Sport",
            vec![
                ("running", "Running"),
                ("swimming", "Swimming"),
                ("basketball", "Basketball"),
            ],
        ),
        (
            "shot",
            "Shot",
            vec![
                ("wide", "Wide"),
                ("close", "Close-up"),
                ("detail", "Detail"),
            ],
        ),
    ]
    .into_iter()
    .map(|(id, name, values)| Dimension {
        id: id.into(),
        name: name.into(),
        values: values
            .into_iter()
            .map(|(id, label)| DimensionValue {
                id: id.into(),
                label: label.into(),
            })
            .collect(),
    })
    .collect();
    let fixtures = [
        ("Sprint start", "day1", "running", "wide", 18),
        ("Finish line", "day1", "running", "close", 24),
        ("Pool warm-up", "day1", "swimming", "wide", 32),
        ("Relay exchange", "day2", "running", "detail", 16),
        ("Freestyle final", "day2", "swimming", "wide", 45),
        ("Tip-off", "day2", "basketball", "wide", 22),
        ("Track medals", "day3", "running", "close", 28),
        ("Pool medals", "day3", "swimming", "close", 26),
        ("Winning basket", "day3", "basketball", "detail", 14),
        ("Crowd reaction", "", "", "close", 12),
        ("Day 2 atmosphere", "day2", "", "wide", 20),
        ("Athletes montage", "day3", "running", "wide", 36),
    ];
    let mut videos: Vec<Video> = fixtures
        .into_iter()
        .enumerate()
        .map(|(index, (title, day, sport, shot, duration))| Video {
            id: format!("clip{:02}", index + 1),
            title: title.into(),
            file_name: format!("DEMO_{:03}.mp4", index + 1),
            duration_seconds: duration,
            assignments: [("day", day), ("sport", sport), ("shot", shot)]
                .into_iter()
                .filter(|(_, value)| !value.is_empty())
                .map(|(dimension, value)| (dimension.into(), BTreeSet::from([value.into()])))
                .collect(),
        })
        .collect();
    videos[11]
        .assignments
        .get_mut("sport")
        .unwrap()
        .insert("swimming".into());
    Snapshot {
        revision: 1,
        dimensions,
        videos,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaves(node: &MapNode) -> Vec<String> {
        match &node.kind {
            NodeKind::Video(id) => vec![id.clone()],
            _ => node.children.iter().flat_map(leaves).collect(),
        }
    }

    #[test]
    fn regrouping_preserves_ids_missing_values_and_multiple_membership() {
        let snapshot = sports_meeting();
        let day = snapshot.tree(&["day".into(), "sport".into()]).unwrap();
        let sport = snapshot.tree(&["sport".into(), "day".into()]).unwrap();
        assert_eq!(day.count, 12);
        assert_eq!(sport.count, 12);
        assert_eq!(
            leaves(&day).into_iter().collect::<BTreeSet<_>>(),
            leaves(&sport).into_iter().collect()
        );
        assert_eq!(leaves(&day).iter().filter(|id| *id == "clip12").count(), 2);
        assert!(matches!(
            &day.children.last().unwrap().kind,
            NodeKind::Group { value: None, .. }
        ));
        assert!(leaves(day.children.last().unwrap()).contains(&"clip10".into()));
        assert_ne!(day.children[0].kind, sport.children[0].kind);
        assert_eq!(leaves(&snapshot.tree(&[]).unwrap()).len(), 12);
    }

    #[test]
    fn hiding_unlabeled_uses_all_project_dimensions_before_the_node_budget() {
        let mut snapshot = sports_meeting();
        let mut partial = snapshot.videos[0].clone();
        partial
            .assignments
            .retain(|dimension, _| dimension == "shot");
        let full = snapshot.videos[1].clone();
        let mut unmarked = snapshot.videos[2].clone();
        unmarked.assignments.clear();
        unmarked.assignments.insert("day".into(), BTreeSet::new());
        // Orphaned dimension IDs do not represent an endpoint in this project.
        unmarked
            .assignments
            .insert("deleted".into(), BTreeSet::from(["obsolete".into()]));
        snapshot.videos = vec![partial.clone(), full.clone(), unmarked.clone()];
        let group_by_day = vec!["day".into()];
        assert_eq!(snapshot.tree(&group_by_day).unwrap().count, 3);
        let filtered = snapshot.project_tree(&group_by_day, true, None).unwrap();
        assert_eq!(filtered.count, 2);
        assert_eq!(leaves(&filtered), vec![full.id.clone(), partial.id.clone()]);
        assert_eq!(filtered.children.last().unwrap().count, 1);
        assert_eq!(
            leaves(&snapshot.project_tree(&[], true, None).unwrap()),
            vec![partial.id.clone(), full.id.clone()]
        );
        for i in 0..MAX_TREE_NODES {
            let mut extra = unmarked.clone();
            extra.id = format!("unlabeled-{i}");
            snapshot.videos.push(extra);
        }
        assert!(snapshot.tree(&group_by_day).is_err());
        assert_eq!(
            snapshot.project_tree(&group_by_day, true, None).unwrap(),
            filtered
        );
        let matches = HashSet::from([partial.id.clone(), unmarked.id.clone()]);
        let queried = snapshot
            .project_tree(&group_by_day, true, Some(&matches))
            .unwrap();
        assert_eq!(leaves(&queried), vec![partial.id.clone()]);
        let including_unlabeled = snapshot
            .project_tree(&group_by_day, false, Some(&matches))
            .unwrap();
        assert_eq!(including_unlabeled.count, 2);
        snapshot.videos = vec![unmarked];
        let empty = snapshot.project_tree(&group_by_day, true, None).unwrap();
        assert_eq!(empty.count, 0);
        assert!(empty.children.is_empty());
        assert_eq!(snapshot.tree(&group_by_day).unwrap().count, 1);
    }

    #[test]
    fn grouping_can_use_every_project_dimension_in_either_order() {
        let dimensions: Vec<_> = (0..MAX_DIMENSIONS)
            .map(|index| Dimension {
                id: format!("dimension-{index}"),
                name: format!("Dimension {index}"),
                values: vec![DimensionValue {
                    id: format!("value-{index}"),
                    label: format!("Value {index}"),
                }],
            })
            .collect();
        let mut video = sports_meeting().videos.remove(0);
        video.assignments.clear();
        for dimension in dimensions.iter().skip(4).step_by(2) {
            video.assignments.insert(
                dimension.id.clone(),
                BTreeSet::from([dimension.values[0].id.clone()]),
            );
        }
        let snapshot = Snapshot {
            revision: 1,
            dimensions,
            videos: vec![video],
        };
        let mut order: Vec<_> = snapshot.dimensions.iter().map(|d| d.id.clone()).collect();
        for _ in 0..2 {
            let tree = snapshot.tree(&order).unwrap();
            let mut node = &tree;
            for id in &order {
                assert_eq!(node.children.len(), 1);
                node = &node.children[0];
                let dimension = snapshot.dimension(id).unwrap();
                assert_eq!(node.count, 1);
                assert_eq!(
                    node.kind,
                    NodeKind::Group {
                        dimension: dimension.id.clone(),
                        value: snapshot.videos[0]
                            .assignments
                            .contains_key(id)
                            .then(|| dimension.values[0].id.clone()),
                    }
                );
            }
            assert_eq!(node.children.len(), 1);
            assert_eq!(
                node.children[0].kind,
                NodeKind::Video(snapshot.videos[0].id.clone())
            );
            assert_eq!(leaves(&tree), vec![snapshot.videos[0].id.clone()]);
            order.reverse();
        }
    }

    #[test]
    fn rejects_invalid_order_and_excessive_expansion() {
        let mut snapshot = sports_meeting();
        assert!(snapshot.tree(&["missing".into()]).is_err());
        assert!(snapshot.tree(&["day".into(), "day".into()]).is_err());
        for dimension in &mut snapshot.dimensions {
            dimension.values = (0..64)
                .map(|n| DimensionValue {
                    id: format!("{}{n}", dimension.id),
                    label: n.to_string(),
                })
                .collect();
            snapshot.videos[0].assignments.insert(
                dimension.id.clone(),
                dimension.values.iter().map(|v| v.id.clone()).collect(),
            );
        }
        assert!(
            snapshot
                .tree(&["day".into(), "sport".into(), "shot".into()])
                .is_err()
        );
    }
}
