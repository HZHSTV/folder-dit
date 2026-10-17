//! Exercise controller actions without constructing an egui context or a view.
use crate::controller::Controller;
use crate::model::empty_rule;
use folder::preferences::{FileView, ProjectConfig};
use folder::tagging::{TagStore, TagTree};
use std::{fs, path::PathBuf, time::SystemTime};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "folder-mvc-actions-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn controller_persists_settings_and_tag_actions_without_a_view() {
    let fixture = Fixture::new();
    let (database, tags) =
        folder::project_storage::open_project_database(&fixture.0, None, None).unwrap();
    let mut controller = Controller::default();
    controller.model.project_root = Some(fixture.0.clone());
    controller.model.tag_path = Some(database.clone());
    controller.model.tags = tags;
    controller.set_autoplay(false);
    controller.set_file_view(FileView::List);
    let config = ProjectConfig::load(&fixture.0).unwrap();
    assert!(!config.autoplay);
    assert_eq!(config.file_view, FileView::List);

    controller.model.draft_rule = empty_rule(TagTree::Category, None);
    controller.model.draft_rule.name = " Nature ".into();
    controller.model.draft_rule.shortcut = Some(" N ".into());
    controller.save_draft_rule();
    let id = controller.model.draft_rule.id;
    assert_ne!(id, 0);
    assert_eq!(controller.model.tags.rules[0].name, "Nature");
    assert_eq!(controller.model.tags.shortcut_target("N"), Some(id));
    controller.model.draft_rule.shortcut = Some("I".into());
    controller.save_draft_rule();
    let saved = TagStore::load_sqlite_readonly(&database).unwrap();
    assert_eq!(saved.shortcut_target("N"), Some(id));
    assert_eq!(saved.shortcut_target("I"), None);

    let path = PathBuf::from("clip.mov");
    controller.apply_tag(&path, id);
    controller.model.manual_date_input = "20260102".into();
    controller.save_manual_date(&path);
    controller.model.manual_date_input = "20260230".into();
    controller.save_manual_date(&path);
    assert_eq!(
        TagStore::load_sqlite_readonly(&database)
            .unwrap()
            .manual_dates[&path],
        "20260102"
    );
    controller.clear_tag(&path, TagTree::Category);
    let saved = TagStore::load_sqlite_readonly(&database).unwrap();
    assert!(
        saved
            .marks
            .get(&path)
            .is_none_or(|mark| mark.category.is_empty())
    );
}
