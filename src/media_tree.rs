//! A directory tree built from the currently visible media paths, without I/O.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MediaTree {
    pub directories: Vec<MediaDirectory>,
    /// Original item indices, in the order supplied by the scanner/filter.
    pub files: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaDirectory {
    pub name: String,
    /// Full project-relative path, suitable as a stable directory identity.
    pub path: PathBuf,
    pub children: MediaTree,
}

impl MediaTree {
    /// Build only the branches represented by the supplied relative file paths.
    ///
    /// Directory labels sort case-insensitively, with original names and paths
    /// breaking ties. Files retain their input order within each directory.
    /// Empty, absolute, and parent-traversal paths are ignored.
    pub fn from_paths<'a>(items: impl IntoIterator<Item = (usize, &'a Path)>) -> Self {
        let mut root = TreeBuilder::default();
        for (index, path) in items {
            let Some(components) = relative_components(path) else {
                continue;
            };
            let Some((_, parents)) = components.split_last() else {
                continue;
            };
            let mut directory = &mut root;
            for parent in parents {
                directory = directory
                    .directories
                    .entry((*parent).to_owned())
                    .or_default();
            }
            directory.files.push(index);
        }
        root.into_tree(Path::new(""))
    }

    /// Flatten in render order: child directories first, then this level's files.
    pub fn file_indices(&self) -> Vec<usize> {
        let mut indices = Vec::with_capacity(self.file_count());
        self.append_file_indices(&mut indices);
        indices
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
            + self
                .directories
                .iter()
                .map(|directory| directory.children.file_count())
                .sum::<usize>()
    }

    fn append_file_indices(&self, indices: &mut Vec<usize>) {
        for directory in &self.directories {
            directory.children.append_file_indices(indices);
        }
        indices.extend_from_slice(&self.files);
    }
}

#[derive(Default)]
struct TreeBuilder {
    directories: BTreeMap<OsString, TreeBuilder>,
    files: Vec<usize>,
}

impl TreeBuilder {
    fn into_tree(self, parent: &Path) -> MediaTree {
        let mut directories: Vec<_> = self
            .directories
            .into_iter()
            .map(|(name, children)| {
                let path = parent.join(&name);
                let children = children.into_tree(&path);
                MediaDirectory {
                    name: name.to_string_lossy().into_owned(),
                    path,
                    children,
                }
            })
            .collect();
        directories.sort_by_cached_key(|directory| {
            (
                directory.name.to_lowercase(),
                directory.name.clone(),
                directory.path.clone(),
            )
        });
        MediaTree {
            directories,
            files: self.files,
        }
    }
}

fn relative_components(path: &Path) -> Option<Vec<&OsStr>> {
    let mut components = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(name) => components.push(name),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(components)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_order_is_deterministic_and_files_keep_scan_order() {
        let items = [
            (8, "zebra/first.mp4"),
            (7, "alpha/first.mp4"),
            (6, "root-later.mp4"),
            (5, "Alpha/first.mp4"),
            (4, "alpha/second.mp4"),
            (3, "root-earlier.mp4"),
            (2, "Beta/first.mp4"),
        ];
        let tree = MediaTree::from_paths(items.map(|(index, path)| (index, Path::new(path))));

        assert_eq!(
            tree.directories
                .iter()
                .map(|directory| directory.name.as_str())
                .collect::<Vec<_>>(),
            ["Alpha", "alpha", "Beta", "zebra"]
        );
        assert_eq!(tree.files, [6, 3]);
        assert_eq!(tree.directories[1].children.files, [7, 4]);
        assert_eq!(tree.file_indices(), [5, 7, 4, 2, 8, 6, 3]);
        assert_eq!(tree.file_count(), items.len());
    }

    #[test]
    fn nested_unicode_folders_with_repeated_basenames_stay_separate() {
        let tree = MediaTree::from_paths([
            (41, Path::new("旅行/素材/海边.mp4")),
            (12, Path::new("采访/素材/人物.mp4")),
            (27, Path::new("旅行/封面.jpg")),
            (99, Path::new("旅行/素材/山景.mp4")),
        ]);

        assert_eq!(tree.directories.len(), 2);
        let travel = tree
            .directories
            .iter()
            .find(|directory| directory.name == "旅行")
            .unwrap();
        let interview = tree
            .directories
            .iter()
            .find(|directory| directory.name == "采访")
            .unwrap();
        assert_eq!(travel.path, Path::new("旅行"));
        assert_eq!(travel.children.directories[0].name, "素材");
        assert_eq!(travel.children.directories[0].path, Path::new("旅行/素材"));
        assert_eq!(interview.children.directories[0].name, "素材");
        assert_eq!(
            interview.children.directories[0].path,
            Path::new("采访/素材")
        );
        assert_eq!(travel.children.file_indices(), [41, 99, 27]);
        assert_eq!(interview.children.file_indices(), [12]);
        assert_eq!(tree.file_count(), 4);
    }

    #[test]
    fn filtered_input_creates_only_matching_branches_and_preserves_indices() {
        let items = [
            Path::new("unused/no-match.mp4"),
            Path::new("matches/nested/selected.mp4"),
            Path::new("matches/hidden.mp4"),
            Path::new("root-match.mp4"),
        ];
        let tree = MediaTree::from_paths(
            items
                .iter()
                .copied()
                .enumerate()
                .filter(|(index, _)| *index == 1 || *index == 3),
        );

        assert_eq!(tree.directories.len(), 1);
        assert_eq!(tree.directories[0].name, "matches");
        assert!(tree.directories[0].children.files.is_empty());
        assert_eq!(tree.file_indices(), [1, 3]);
        assert_eq!(tree.file_count(), 2);
        let empty = MediaTree::from_paths(std::iter::empty());
        assert!(empty.directories.is_empty());
        assert!(empty.file_indices().is_empty());
        assert_eq!(empty.file_count(), 0);
    }

    #[test]
    fn paths_outside_the_relative_tree_are_ignored_without_io() {
        let tree = MediaTree::from_paths([
            (0, Path::new("")),
            (1, Path::new(".")),
            (2, Path::new("../outside.mp4")),
            (3, Path::new("folder/../../outside.mp4")),
            (4, Path::new("/absolute.mp4")),
            (5, Path::new("./nested/video.mp4")),
            (6, Path::new("root.mp4")),
        ]);

        assert_eq!(tree.file_indices(), [5, 6]);
        assert_eq!(tree.directories[0].path, Path::new("nested"));
        assert_eq!(tree.file_count(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_directory_paths_keep_distinct_identities() {
        use std::os::unix::ffi::OsStringExt;

        let first = PathBuf::from(OsString::from_vec(b"folder-\xfe".to_vec())).join("one.mp4");
        let second = PathBuf::from(OsString::from_vec(b"folder-\xff".to_vec())).join("two.mp4");
        let tree = MediaTree::from_paths([(1, second.as_path()), (0, first.as_path())]);

        assert_eq!(tree.directories.len(), 2);
        assert_eq!(tree.directories[0].name, tree.directories[1].name);
        assert_ne!(tree.directories[0].path, tree.directories[1].path);
        assert_eq!(tree.file_indices(), [0, 1]);
    }
}
