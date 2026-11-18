use super::*;

struct Fixture {
    root: PathBuf,
    app: FolderApp,
    context: egui::Context,
}

impl Fixture {
    fn new() -> Self {
        let root = env::temp_dir().join(format!(
            "folder-tag-merge-ui-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let (database, mut tags) =
            folder::project_storage::open_project_database(&root, None, None).unwrap();
        for (id, parent, name) in [
            (1, None, "Nature"),
            (2, Some(1), "Birds"),
            (10, None, " nature "),
            (11, Some(10), "birds"),
            (12, Some(11), "Finch"),
        ] {
            let mut rule = crate::model::empty_rule(TagTree::Category, parent);
            rule.id = id;
            rule.name = name.into();
            tags.rules.push(rule);
        }
        tags.marks.insert(
            "clip.mov".into(),
            TagMark {
                category: vec![10, 11, 12],
                shot: vec![],
                ..TagMark::default()
            },
        );
        tags.display_labels
            .insert("clip.mov".into(), "Preserved label".into());
        tags.save_project_refresh(&database).unwrap();
        let mut app = FolderApp::default();
        app.controller.model.project_root = Some(root.clone());
        app.controller.model.tag_path = Some(database);
        app.controller.model.tags = tags;
        app.controller.model.show_rules = true;
        app.controller.model.draft_rule.name = "Unsaved draft".into();
        let context = egui::Context::default();
        context.style_mut(|style| style.animation_time = 0.0);
        Self { root, app, context }
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
        self.context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 1000.0),
                )),
                events,
                ..Default::default()
            },
            |context| self.app.show_tag_rules(context),
        )
    }

    fn click(&mut self, label: &str) {
        self.frame(vec![]);
        let output = self.frame(vec![]);
        let position = output
            .shapes
            .iter()
            .find_map(|shape| {
                if let egui::Shape::Text(text) = &shape.shape
                    && text.galley.job.text == label
                {
                    Some(text.pos + text.galley.size() / 2.0)
                } else {
                    None
                }
            })
            .unwrap_or_else(|| panic!("button not visible: {label}"));
        for pressed in [true, false] {
            self.frame(vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }
    }

    fn database_bytes(&self) -> Vec<u8> {
        std::fs::read(self.app.controller.model.tag_path.as_ref().unwrap()).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn native_dimension_rename_preserves_assignments_and_rejects_stale_edits() {
    let mut fixture = Fixture::new();
    let before = fixture.database_bytes();
    fixture.click("重命名维度");
    fixture
        .app
        .view
        .dimension_edit
        .as_mut()
        .unwrap()
        .dimension
        .name = "Sport".into();
    fixture.click("取消重命名");
    assert_eq!(fixture.database_bytes(), before);

    fixture.click("重命名维度");
    fixture
        .app
        .view
        .dimension_edit
        .as_mut()
        .unwrap()
        .dimension
        .name = "Sport".into();
    fixture.click("保存维度");
    assert!(fixture.app.view.dimension_edit.is_none());
    let saved =
        TagStore::load_project_readonly(fixture.app.controller.model.tag_path.as_ref().unwrap())
            .unwrap();
    assert_eq!(saved.dimensions[0].name, "Sport");
    assert_eq!(saved.dimensions[0].id, TagTree::Category);
    assert_eq!(saved.rules.len(), 5);
    assert_eq!(
        saved.marks[PathBuf::from("clip.mov").as_path()].category,
        [10, 11, 12]
    );
    assert_eq!(
        saved.display_label(PathBuf::from("clip.mov").as_path()),
        Some("Preserved label")
    );

    let before = fixture.database_bytes();
    fixture.click("重命名维度");
    fixture
        .app
        .view
        .dimension_edit
        .as_mut()
        .unwrap()
        .dimension
        .name = "Stale".into();
    fixture.app.controller.model.tags.rules[0].order += 1;
    fixture.click("保存维度");
    assert_eq!(
        fixture.app.controller.model.message,
        "标签规则已更新，请重新加载"
    );
    assert_eq!(fixture.database_bytes(), before);
    fixture.app.controller.model.scan_generation += 1;
    fixture.frame(vec![]);
    assert!(fixture.app.view.dimension_edit.is_none());
}

#[test]
fn native_tag_merge_requires_confirmation_and_preserves_cancelled_draft() {
    let mut fixture = Fixture::new();
    let before = fixture.database_bytes();
    fixture.click("查看并合并");
    assert!(fixture.app.view.tag_merge_confirmation.is_some());
    assert_eq!(fixture.database_bytes(), before);
    fixture.click("取消");
    assert!(fixture.app.view.tag_merge_confirmation.is_none());
    assert_eq!(
        fixture.app.controller.model.draft_rule.name,
        "Unsaved draft"
    );
    assert_eq!(fixture.database_bytes(), before);

    fixture.click("查看并合并");
    fixture.click("确认合并");
    assert!(fixture.app.view.tag_merge_confirmation.is_none());
    assert!(fixture.app.controller.model.draft_rule.name.is_empty());
    let saved =
        TagStore::load_project_readonly(fixture.app.controller.model.tag_path.as_ref().unwrap())
            .unwrap();
    assert_eq!(saved.rules.len(), 3);
    assert_eq!(
        saved.marks[PathBuf::from("clip.mov").as_path()].category,
        [1, 2, 12]
    );
    assert_eq!(
        saved.display_label(PathBuf::from("clip.mov").as_path()),
        Some("Preserved label")
    );
}

#[test]
fn native_tag_merge_rejects_stale_rules_and_clears_old_project_confirmation() {
    let mut fixture = Fixture::new();
    let before = fixture.database_bytes();
    fixture.click("查看并合并");
    fixture.app.controller.model.tags.rules[0].order += 1;
    fixture.click("确认合并");
    assert_eq!(
        fixture.app.controller.model.message,
        "标签规则已更新，请重新查看后再合并"
    );
    assert_eq!(fixture.app.controller.model.tags.rules.len(), 5);
    assert_eq!(
        fixture.app.controller.model.draft_rule.name,
        "Unsaved draft"
    );
    assert_eq!(fixture.database_bytes(), before);

    fixture.click("查看并合并");
    fixture.app.controller.model.scan_generation += 1;
    fixture.frame(vec![]);
    assert!(fixture.app.view.tag_merge_confirmation.is_none());
    assert_eq!(fixture.database_bytes(), before);
}
