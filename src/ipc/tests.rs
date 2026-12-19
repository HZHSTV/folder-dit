use super::*;
use crate::services::media::DecodedImage;
use crate::services::playback::PlaybackControl;
use base64::Engine;
use folder::preferences::{FileView, ProjectConfig};
use folder::tagging::TagRule;
use serde_json::{Value, json};
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

static FIXTURE_SEQUENCE: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "folder-ipc-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            FIXTURE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).unwrap();
        Self(root)
    }
    fn session(&self) -> Session {
        let mut session = Session::default();
        session.controller.model.project_root = Some(self.0.clone());
        session.controller.model.tag_path = Some(self.0.join(".dit-folder/project.lbug"));
        session.controller.model.preferences.autoplay = false;
        let path = self.0.join("source.mp4");
        std::fs::write(&path, b"unchanged fixture source").unwrap();
        session.controller.model.items.push(folder::MediaItem {
            relative_path: PathBuf::from("source.mp4"),
            absolute_path: path.clone(),
            media_type: folder::MediaType::Video,
            status: folder::MediaStatus::Ready,
            size: 24,
            modified: None,
            probe_error: None,
            metadata: Some(folder::MediaMetadata {
                duration_seconds: Some(10.0),
                frame_rate: None,
                width: Some(4),
                height: Some(4),
                video_codec: Some("h264".into()),
                audio_codec: None,
                has_audio: false,
                capture_time: None,
            }),
        });
        session.controller.model.selected = Some(0);
        session.controller.model.preview_path = Some(path);
        session.refresh_identity();
        session
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn execute(session: &mut Session, mut value: Value) -> Result<(), String> {
    if matches!(value["type"].as_str(), Some("save_rule" | "delete_rule"))
        && value.get("expectedRevision").is_none()
    {
        value["expectedRevision"] = session.snapshot()["rulesRevision"].clone();
    }
    let request =
        parse_request(&serde_json::to_vec(&json!({"id": 1, "command": value})).unwrap()).unwrap();
    session
        .execute(request.command, &Repaint::default())
        .map(|_| ())
}

#[test]
fn video_map_search_returns_original_video_indices_without_changing_shared_state() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let model = &mut session.controller.model;
    let mut photo = model.items[0].clone();
    photo.media_type = folder::MediaType::Image;
    photo.relative_path = "photo.jpg".into();
    let mut interview = model.items[0].clone();
    interview.relative_path = "interview.mp4".into();
    model.items.extend([photo, interview]);
    model.query = "photo".into();
    session.refresh_identity();
    let before = session.snapshot();
    let mut filters =
        crate::search_query::parse("type:video AND (interview OR duration:>30) AND NOT draft")
            .unwrap();
    let expression = filters
        .as_object_mut()
        .unwrap()
        .remove("expression")
        .unwrap();
    let mut query = json!({"type":"search_video_map","projectGeneration":session.generation,
                           "mapRevision":before["mapRevision"], "criteria":filters, "expression":expression});
    let run = |session: &mut Session, value: &Value| {
        session.execute(
            serde_json::from_value(value.clone()).unwrap(),
            &Repaint::default(),
        )
    };
    assert_eq!(run(&mut session, &query).unwrap(), Some(vec![2]));
    assert_eq!(session.snapshot(), before);
    query["criteria"]["query"] = json!("conflicts with expression");
    assert!(run(&mut session, &query).is_err());
    query["criteria"] = json!({});
    query["expression"] = Value::Null;
    assert_eq!(run(&mut session, &query).unwrap(), Some(vec![0, 2]));
    query["mapRevision"] = json!("stale");
    assert_eq!(
        run(&mut session, &query).unwrap_err(),
        crate::model::STALE_MAP_SEARCH
    );
    query["mapRevision"] = before["mapRevision"].clone();
    query["projectGeneration"] = json!(session.generation + 1);
    assert_eq!(
        run(&mut session, &query).unwrap_err(),
        crate::model::STALE_MAP_SEARCH
    );
    assert_eq!(session.snapshot(), before);
}

#[test]
fn tag_names_at_the_utf8_limit_round_trip_and_oversized_edits_preserve_the_saved_rule() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    // 170 CJK characters and two ASCII characters occupy exactly 512 bytes.
    let name = format!("{}AB", "镜".repeat(170));
    assert_eq!(name.len(), folder::tagging::MAX_TAG_NAME_BYTES);
    let mut rule = json!({"id":0, "tree":"category", "parent":null, "name":format!(" {name} "),
                          "shortcut":"Q", "order":0, "ignoreShortMedia":null});
    execute(&mut session, json!({"type":"save_rule","rule":rule})).unwrap();
    let saved = session.snapshot();
    let stored = saved["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == name)
        .unwrap();
    assert_eq!(stored["shortcut"], "Q");
    rule["id"] = stored["id"].clone();
    rule["name"] = json!(format!("{name}X"));
    assert_eq!(
        execute(&mut session, json!({"type":"save_rule","rule":rule})).unwrap_err(),
        "标签名称不能超过 512 个 UTF-8 字节"
    );
    assert_eq!(session.snapshot()["rules"], saved["rules"]);
    assert_eq!(session.snapshot()["rulesRevision"], saved["rulesRevision"]);
}

#[test]
fn ipc_stale_tag_drafts_cannot_overwrite_or_delete_newer_rules() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let rule = json!({"id":0,"tree":"category","parent":null,"name":"Original","shortcut":"A","order":0,"ignoreShortMedia":null});
    let initial = session.snapshot()["rulesRevision"].clone();
    for command in [
        json!({"type":"save_rule","rule":rule}),
        json!({"type":"delete_rule","id":1}),
    ] {
        assert!(
            parse_request(&serde_json::to_vec(&json!({"id":1,"command":command})).unwrap())
                .is_err()
        );
    }
    execute(
        &mut session,
        json!({"type":"save_rule","rule":rule,"expectedRevision":initial}),
    )
    .unwrap();
    let original = session.snapshot();
    let mut newer = original["rules"][0].clone();
    newer["name"] = json!("Changed elsewhere");
    execute(
        &mut session,
        json!({"type":"save_rule","rule":newer,"expectedRevision":original["rulesRevision"]}),
    )
    .unwrap();
    let current = session.snapshot();
    let path = session.controller.model.tag_path.as_ref().unwrap();
    let before = std::fs::read(path).unwrap();
    for command in [
        json!({"type":"save_rule","rule":original["rules"][0],"expectedRevision":original["rulesRevision"]}),
        json!({"type":"delete_rule","id":newer["id"],"expectedRevision":original["rulesRevision"]}),
    ] {
        assert!(
            execute(&mut session, command)
                .unwrap_err()
                .contains("标签规则已更新")
        );
        assert_eq!(session.snapshot()["rules"], current["rules"]);
        assert_eq!(
            std::fs::read(session.controller.model.tag_path.as_ref().unwrap()).unwrap(),
            before
        );
    }
    execute(
        &mut session,
        json!({"type":"delete_rule","id":newer["id"],"expectedRevision":current["rulesRevision"]}),
    )
    .unwrap();
    assert!(session.snapshot()["rules"].as_array().unwrap().is_empty());
    assert_eq!(
        std::fs::read(fixture.0.join("source.mp4")).unwrap(),
        b"unchanged fixture source"
    );
}

#[test]
fn preset_roundtrip_preserves_sources_selection_ranges_and_existing_assignments() {
    let source = Fixture::new();
    let target = Fixture::new();
    let mut exporter = source.session();
    exporter
        .controller
        .load_appearance(Ok(source.0.join("appearance.json")));
    execute(
        &mut exporter,
        json!({"type":"fullscreen_default","enabled":true}),
    )
    .unwrap();
    execute(&mut exporter, json!({"type":"save_rule","rule":{
        "id":0,"tree":"category","parent":null,"name":"Nature","shortcut":"A","order":0,"ignoreShortMedia":null
    }})).unwrap();
    let preset = source.0.join("preset.json");
    execute(&mut exporter, json!({"type":"export_preset","path":preset})).unwrap();
    assert!(execute(&mut exporter, json!({"type":"export_preset","path":preset})).is_err());
    let bytes = std::fs::read(&preset).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("source.mp4"));
    let exported: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(exported["format"], "folder-dit-tag-preset");
    assert!(exported.get("playback").is_none());
    assert!(exported.get("appearance").is_none());
    let mut session = target.session();
    session
        .controller
        .load_appearance(Ok(target.0.join("appearance.json")));
    execute(&mut session, json!({"type":"save_rule","rule":{
        "id":0,"tree":"category","parent":null,"name":"Existing","shortcut":"B","order":0,"ignoreShortMedia":null
    }})).unwrap();
    let id = session.controller.model.tags.rules[0].id;
    execute(&mut session, json!({"type":"apply_tag","id":id})).unwrap();
    session
        .controller
        .model
        .tags
        .display_labels
        .insert("source.mp4".into(), "Keep this label".into());
    session.controller.model.preferences.proxy.directory = Some(".dit-folder/proxies".into());
    session
        .controller
        .model
        .preferences
        .save(&target.0)
        .unwrap();
    execute(
        &mut session,
        json!({"type":"fullscreen_default","enabled":false}),
    )
    .unwrap();
    let config_before = std::fs::read(ProjectConfig::path(&target.0)).unwrap();
    let appearance_before = std::fs::read(target.0.join("appearance.json")).unwrap();
    let preferences_before = session.snapshot()["preferences"].clone();
    session.controller.model.preview_seconds = 4.0;
    session.controller.model.split_in = Some(1.0);
    session.controller.model.split_out = Some(8.0);
    execute(&mut session, json!({"type":"import_preset","path":preset})).unwrap();
    let state = session.snapshot();
    assert_eq!(state["appearance"]["fullscreen"], false);
    assert_eq!(state["preferences"], preferences_before);
    assert_eq!(
        std::fs::read(ProjectConfig::path(&target.0)).unwrap(),
        config_before
    );
    assert_eq!(
        std::fs::read(target.0.join("appearance.json")).unwrap(),
        appearance_before
    );
    assert_eq!(state["selected"], 0);
    assert_eq!(state["preview"]["seconds"], 4.0);
    assert_eq!(state["preview"]["splitIn"], 1.0);
    assert_eq!(state["preview"]["splitOut"], 8.0);
    assert_eq!(state["items"][0]["category"], json!([id]));
    assert_eq!(state["items"][0]["displayLabel"], "Keep this label");
    assert_eq!(session.controller.model.tags.rules.len(), 2);
    assert_eq!(
        ProjectConfig::load(&target.0).unwrap().proxy.directory,
        Some(".dit-folder/proxies".into())
    );
    assert_eq!(
        std::fs::read(target.0.join("source.mp4")).unwrap(),
        b"unchanged fixture source"
    );
    execute(&mut session, json!({"type":"import_preset","path":preset})).unwrap();
    assert_eq!(session.controller.model.tags.rules.len(), 2);
}

#[test]
fn preset_export_preserves_plain_labels_and_omits_modified_app_shortcuts() {
    use folder::tagging::{TagStore, TagTree};
    let source = Fixture::new();
    let target = Fixture::new();
    let mut exporter = source.session();
    let mut tags = TagStore::default();
    for (id, parent, tree, shortcut) in [
        (10, None, TagTree::Category, "I"),
        (11, Some(10), TagTree::Category, "O"),
        (12, None, TagTree::Shot, "Ctrl+I"),
        (13, Some(12), TagTree::Shot, "Ctrl+O"),
    ] {
        tags.rules.push(TagRule {
            id,
            parent,
            tree,
            name: format!("Tag {id}"),
            shortcut: Some(shortcut.into()),
            order: id as u32,
            ignore_short_media: Some(true),
        });
    }
    assert!(exporter.controller.commit_tags(tags));
    let original = exporter.controller.model.tags.rules.clone();
    let database = source.0.join(".dit-folder/project.lbug");
    let saved = std::fs::read(&database).unwrap();
    let path = source.0.join("legacy-preset.json");
    execute(&mut exporter, json!({"type":"export_preset","path":path})).unwrap();
    assert!(
        exporter
            .controller
            .model
            .message
            .contains("已省略应用保留快捷键")
    );
    assert_eq!(exporter.controller.model.tags.rules, original);
    assert_eq!(std::fs::read(&database).unwrap(), saved);
    let preset = folder::preset::Preset::read(&path).unwrap();
    let mut expected = original;
    expected[2].shortcut = None;
    expected[3].shortcut = None;
    assert_eq!(preset.rules, expected);

    let mut importer = target.session();
    for _ in 0..2 {
        execute(&mut importer, json!({"type":"import_preset","path":path})).unwrap();
    }
    let imported = &importer.controller.model.tags;
    assert_eq!(imported.rules.len(), 4);
    for rule in &expected {
        let actual = imported
            .rules
            .iter()
            .find(|item| item.name == rule.name)
            .unwrap();
        assert_eq!(actual.shortcut, rule.shortcut);
        assert_eq!(actual.tree, rule.tree);
        assert_eq!(actual.order, rule.order);
        assert_eq!(actual.ignore_short_media, rule.ignore_short_media);
        let parent_name = actual.parent.map(|id| {
            &imported
                .rules
                .iter()
                .find(|item| item.id == id)
                .unwrap()
                .name
        });
        let expected_parent_name = rule
            .parent
            .map(|id| &expected.iter().find(|item| item.id == id).unwrap().name);
        assert_eq!(parent_name, expected_parent_name);
    }
    assert_eq!(std::fs::read(&database).unwrap(), saved);
}

#[test]
fn preset_validation_and_database_failure_preserve_settings() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let appearance = fixture.0.join("appearance.json");
    session.controller.load_appearance(Ok(appearance.clone()));
    session
        .controller
        .model
        .preferences
        .save(&fixture.0)
        .unwrap();
    execute(
        &mut session,
        json!({"type":"fullscreen_default","enabled":false}),
    )
    .unwrap();
    let config_before = std::fs::read(ProjectConfig::path(&fixture.0)).unwrap();
    let appearance_before = std::fs::read(&appearance).unwrap();
    let path = fixture.0.join("preset.json");
    execute(&mut session, json!({"type":"export_preset","path":path})).unwrap();
    let valid: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for invalid in [
        {
            let mut value = valid.clone();
            value["version"] = json!(99);
            value
        },
        {
            let mut value = valid.clone();
            value["playback"]["idleSeconds"] = json!(4);
            value
        },
        {
            let mut value = valid.clone();
            value["playback"]["directory"] = json!("/tmp");
            value
        },
        {
            let mut value = valid.clone();
            value["appearance"]["fullscreen"] = json!("true");
            value
        },
    ] {
        std::fs::write(&path, serde_json::to_vec(&invalid).unwrap()).unwrap();
        assert!(execute(&mut session, json!({"type":"import_preset","path":path})).is_err());
        assert_eq!(
            std::fs::read(ProjectConfig::path(&fixture.0)).unwrap(),
            config_before
        );
        assert_eq!(std::fs::read(&appearance).unwrap(), appearance_before);
    }
    let mut changed = valid;
    changed["rules"] = json!([{"id":1,"tree":"category","parent":null,"name":"Imported","shortcut":"A","order":0,"ignoreShortMedia":null}]);
    std::fs::write(&path, serde_json::to_vec(&changed).unwrap()).unwrap();
    // Failed tag persistence cannot change the live rules or any preferences.
    session.controller.model.tag_path = Some(fixture.0.clone());
    assert!(execute(&mut session, json!({"type":"import_preset","path":path})).is_err());
    assert_eq!(
        std::fs::read(ProjectConfig::path(&fixture.0)).unwrap(),
        config_before
    );
    assert_eq!(std::fs::read(&appearance).unwrap(), appearance_before);
    assert!(!session.controller.model.preferences.autoplay);
    assert!(!session.controller.model.fullscreen);
    assert!(session.controller.model.tags.rules.is_empty());
    session.controller.model.tag_path = Some(fixture.0.join(".dit-folder/project.lbug"));
    std::fs::write(ProjectConfig::path(&fixture.0), b"invalid project settings").unwrap();
    std::fs::write(&appearance, b"invalid appearance settings").unwrap();
    session.controller.model.config_error = Some("invalid".into());
    session.controller.model.appearance_error = Some("invalid".into());
    execute(&mut session, json!({"type":"import_preset","path":path})).unwrap();
    assert_eq!(session.controller.model.tags.rules[0].name, "Imported");
    assert_eq!(
        std::fs::read(ProjectConfig::path(&fixture.0)).unwrap(),
        b"invalid project settings"
    );
    assert_eq!(
        std::fs::read(&appearance).unwrap(),
        b"invalid appearance settings"
    );
}

#[test]
fn duplicate_merge_requires_the_reviewed_rule_revision() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    execute(&mut session, json!({"type":"save_rule","rule":{
        "id":0,"tree":"shot","parent":null,"name":"Wide","shortcut":null,"order":0,"ignoreShortMedia":null
    }})).unwrap();
    let mut duplicate = session.controller.model.tags.rules[0].clone();
    duplicate.id = 88;
    session.controller.model.tags.rules.push(duplicate);
    let before = session.controller.model.tags.rules.clone();
    assert!(
        execute(
            &mut session,
            json!({"type":"merge_duplicate_rules","expectedRevision":"old"})
        )
        .is_err()
    );
    assert_eq!(session.controller.model.tags.rules, before);
    let revision = session.snapshot()["rulesRevision"].clone();
    execute(
        &mut session,
        json!({"type":"merge_duplicate_rules","expectedRevision":revision}),
    )
    .unwrap();
    assert_eq!(session.controller.model.tags.rules.len(), 1);
}

#[test]
fn ipc_protocol_rejects_unknown_fields_and_invalid_ids() {
    for value in [
        json!({"id": 1, "command": {"type": "shell", "command": "anything"}}),
        json!({"id": 1, "command": {"type": "select", "index": -1}}),
        json!({"id": 1, "command": {"type": "idle_delay", "seconds": 15.5}}),
        json!({"id": 1, "command": {"type": "idle_delay", "seconds": -1}}),
        json!({"id": 1, "command": {"type": "select", "index": 0, "path": "/tmp/file"}}),
        json!({"id": 1.5, "command": {"type": "snapshot"}}),
        json!({"id": 0, "command": {"type": "snapshot"}}),
        json!({"id": protocol::MAX_SAFE_ID + 1, "command": {"type": "snapshot"}}),
        json!({"id": 1, "command": {"type": "mark", "mark_in": true}}),
        json!({"id": 1, "command": {"type": "snapshot"}, "extra": true}),
    ] {
        assert!(
            parse_request(&serde_json::to_vec(&value).unwrap()).is_err(),
            "accepted {value}"
        );
    }
    let request = parse_request(br#"{"id":4,"command":{"type":"mark","markIn":true}}"#).unwrap();
    assert!(matches!(request.command, Command::Mark { mark_in: true }));
    assert_eq!(
        parse_request(br#"{"id":12,"command":{"type":"invalid"}}"#)
            .unwrap_err()
            .0,
        12
    );
    assert!(parse_request(b"not json").is_err());
}
#[test]
fn ipc_organization_requires_a_reviewed_plan_and_exposes_it_in_state() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    assert!(execute(&mut session, json!({"type": "execute_organization"})).is_err());
    execute(&mut session, json!({"type": "prepare_organization"})).unwrap();
    let plan = session.snapshot()["organizePlan"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(plan.len(), 1);
    assert_eq!(plan[0]["source"], "source.mp4");
    assert_eq!(plan[0]["destination"], "source.mp4");
    execute(&mut session, json!({"type": "close_organization"})).unwrap();
    assert!(session.snapshot()["organizePlan"].is_null());
    assert!(execute(&mut session, json!({"type": "execute_organization"})).is_err());
}

#[test]
fn ipc_organization_acknowledges_start_and_keeps_cancel_available() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    session.controller.model.preferences.playback_mode =
        folder::preferences::PlaybackMode::SourceTape;
    let tape_revision = session.controller.model.source_tape().revision;
    let selected = session.controller.model.selected;
    let database = session.controller.model.tag_path.clone().unwrap();
    std::fs::create_dir_all(database.parent().unwrap()).unwrap();
    session
        .controller
        .model
        .tags
        .save_sqlite(&database)
        .unwrap();
    execute(&mut session, json!({"type": "prepare_organization"})).unwrap();
    execute(&mut session, json!({"type": "execute_organization"})).unwrap();
    // Completion is applied by a later controller tick. The dispatch returns
    // with a job handle even when this tiny fixture finishes immediately.
    assert_eq!(session.snapshot()["organizing"], true);
    assert!(session.snapshot()["organizePlan"].is_null());
    assert_eq!(session.snapshot()["preview"]["canExport"], false);
    for command in [
        json!({"type": "toggle_playback"}),
        json!({"type": "step", "forward": true}),
        json!({"type": "source_tape_seek", "seconds": 0.0, "revision": tape_revision}),
        json!({"type": "refresh"}),
        json!({"type": "select", "index": 0}),
        json!({"type": "generate_all_labels"}),
        json!({"type": "execute_organization"}),
    ] {
        assert!(execute(&mut session, command).unwrap_err().contains("整理"));
    }
    assert_eq!(session.controller.model.selected, selected);
    assert!(!session.controller.model.is_playing);
    assert!(!session.controller.model.autoplay_pending);
    execute(&mut session, json!({"type": "snapshot"})).unwrap();
    execute(&mut session, json!({"type": "dialog", "open": false})).unwrap();
    execute(&mut session, json!({"type": "cancel_organization"})).unwrap();
    execute(&mut session, json!({"type": "shutdown"})).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while session.controller.organization_running() && Instant::now() < deadline {
        session.controller.poll_workers(&Repaint::default());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(session.snapshot()["organizing"], false);
    assert!(session.snapshot()["organizationReport"].is_string());
    assert!(fixture.0.join("source.mp4").exists());
}
#[test]
fn ipc_transport_caps_input_and_handles_unterminated_last_line() {
    let (sender, receiver) = mpsc::sync_channel(2);
    transport::read_input(
        Cursor::new(vec![b'x'; transport::MAX_LINE_BYTES + 1]),
        sender,
    );
    assert!(matches!(
        receiver.recv().unwrap(),
        transport::Input::Failure(_)
    ));
    let (sender, receiver) = mpsc::sync_channel(3);
    transport::read_input(Cursor::new(b"one\ntwo"), sender);
    assert!(matches!(receiver.recv().unwrap(), transport::Input::Line(line) if line == b"one\n"));
    assert!(matches!(receiver.recv().unwrap(), transport::Input::Line(line) if line == b"two"));
    assert!(matches!(receiver.recv().unwrap(), transport::Input::Eof));
}
#[test]
fn ipc_shutdown_and_eof_deliver_json_only_and_return() {
    let fixture = Fixture::new();
    for shutdown in [false, true] {
        let (sender, receiver) = mpsc::sync_channel(2);
        if shutdown {
            sender
                .send(transport::Input::Line(
                    br#"{"id":7,"command":{"type":"shutdown"}}"#.to_vec(),
                ))
                .unwrap();
        }
        sender.send(transport::Input::Eof).unwrap();
        let (writer, output) = mpsc::sync_channel(16);
        let started = Instant::now();
        run_session(
            receiver,
            &writer,
            &AtomicBool::new(false),
            Ok(fixture.0.join("appearance.json")),
        )
        .unwrap();
        assert!(started.elapsed() < Duration::from_secs(1));
        drop(writer);
        let mut bytes = Vec::new();
        transport::write_output(&mut bytes, output).unwrap();
        let messages: Vec<Value> = std::str::from_utf8(&bytes)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(messages[0]["event"], "state");
        if shutdown {
            assert_eq!(messages.last().unwrap(), &json!({"id": 7, "ok": true}));
        }
    }
}
#[test]
fn ipc_full_output_does_not_block_shutdown_or_accumulate_replies() {
    let fixture = Fixture::new();
    let (writer, _output) = mpsc::sync_channel(1);
    writer.send(vec![1]).unwrap();
    let (_sender, receiver) = mpsc::sync_channel(1);
    let started = Instant::now();
    assert!(
        run_session(
            receiver,
            &writer,
            &AtomicBool::new(false),
            Ok(fixture.0.join("appearance.json"))
        )
        .unwrap_err()
        .contains("not consuming")
    );
    assert!(started.elapsed() < Duration::from_millis(250));
    assert!(!enqueue_optional(&writer, vec![2]).unwrap());
}
#[test]
fn ipc_drop_stops_controller_preview_work() {
    let control = Arc::new(PlaybackControl::default());
    {
        let mut session = Session::default();
        session.controller.preview_control = Some(Arc::clone(&control));
    }
    assert!(control.stop.load(Ordering::Relaxed));
}
#[test]
fn ipc_selection_and_seek_bounds_preserve_state() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    assert!(execute(&mut session, json!({"type": "select", "index": 99})).is_err());
    assert_eq!(session.controller.model.selected, Some(0));
    for seconds in [-1.0, 10.01, f64::INFINITY, f64::NAN] {
        assert!(
            session
                .execute(Command::Seek { seconds }, &Repaint::default())
                .is_err()
        );
        assert_eq!(session.controller.model.preview_seconds, 0.0);
    }
    execute(&mut session, json!({"type": "seek", "seconds": 8.0})).unwrap();
    execute(&mut session, json!({"type": "mark", "markIn": false})).unwrap();
    execute(&mut session, json!({"type": "seek", "seconds": 9.0})).unwrap();
    execute(&mut session, json!({"type": "mark", "markIn": true})).unwrap();
    assert_eq!(session.controller.selected_video_range(), Some((8.0, 9.0)));
    execute(&mut session, json!({"type": "clear_mark", "markIn": true})).unwrap();
    assert_eq!(session.controller.model.split_in, None);
    assert_eq!(session.controller.model.split_out, Some(9.0));
    assert_eq!(
        std::fs::read(fixture.0.join("source.mp4")).unwrap(),
        b"unchanged fixture source"
    );
}
#[test]
fn ipc_settings_reject_invalid_authoritative_config_without_overwrite() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let path = ProjectConfig::path(&fixture.0);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"invalid original settings").unwrap();
    session.controller.load_project_config();
    assert!(session.controller.model.config_error.is_some());
    for command in [
        json!({"type": "autoplay", "enabled": true}),
        json!({"type": "video_acceleration", "decode": "hardware", "encode": "software"}),
        json!({"type": "idle_render", "enabled": false}),
        json!({"type": "idle_delay", "seconds": 45}),
        json!({"type": "hardware_decode", "enabled": false}),
        json!({"type": "file_view", "value": "list"}),
        json!({"type": "copy_verification", "enabled": false}),
        json!({"type": "proxy_location", "path": fixture.0}),
    ] {
        assert!(execute(&mut session, command).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"invalid original settings");
    }
}
#[test]
fn ipc_settings_persist_only_in_temporary_project() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    assert_eq!(session.snapshot()["preferences"]["copyVerifyHash"], true);
    assert_eq!(session.snapshot()["preferences"]["idleSeconds"], 15);
    for seconds in [0, 4, 3601] {
        assert!(
            execute(
                &mut session,
                json!({"type": "idle_delay", "seconds": seconds})
            )
            .is_err()
        );
        assert_eq!(session.snapshot()["preferences"]["idleSeconds"], 15);
    }
    execute(&mut session, json!({"type": "idle_delay", "seconds": 45})).unwrap();
    assert_eq!(session.snapshot()["preferences"]["idleSeconds"], 45);
    execute(
        &mut session,
        json!({"type": "copy_verification", "enabled": false}),
    )
    .unwrap();
    execute(&mut session, json!({"type": "autoplay", "enabled": false})).unwrap();
    execute(
        &mut session,
        json!({"type": "idle_render", "enabled": false}),
    )
    .unwrap();
    execute(
        &mut session,
        json!({"type": "hardware_decode", "enabled": false}),
    )
    .unwrap();
    assert!(
        !ProjectConfig::load(&fixture.0)
            .unwrap()
            .proxy
            .hardware_decode
    );
    execute(&mut session, json!({"type": "file_view", "value": "list"})).unwrap();
    execute(
        &mut session,
        json!({"type": "video_acceleration", "decode": "hardware", "encode": "software"}),
    )
    .unwrap();
    let settings = ProjectConfig::load(&fixture.0).unwrap();
    assert!(!settings.autoplay);
    assert!(!settings.copy_verify_hash);
    assert_eq!(session.snapshot()["preferences"]["copyVerifyHash"], false);
    session.controller.load_project_config();
    assert!(!session.controller.model.preferences.copy_verify_hash);
    assert!(!settings.proxy.idle_render);
    assert_eq!(settings.proxy.idle_seconds, 45);
    assert!(settings.proxy.hardware_decode);
    assert_eq!(settings.file_view, FileView::List);
    assert_eq!(
        settings.video.decode,
        folder::preferences::AccelerationMode::Hardware
    );
    assert_eq!(
        settings.video.encode,
        folder::preferences::AccelerationMode::Software
    );
    assert_eq!(
        session.snapshot()["preferences"]["video"],
        json!({"decode":"hardware", "encode":"software"})
    );
}

#[test]
fn failed_copy_setting_save_preserves_in_memory_preference() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let blocked_root = fixture.0.join("not-a-directory");
    std::fs::write(&blocked_root, b"preserve").unwrap();
    session.controller.model.project_root = Some(blocked_root.clone());
    assert!(
        execute(
            &mut session,
            json!({"type": "copy_verification", "enabled": false})
        )
        .is_err()
    );
    assert!(session.controller.model.preferences.copy_verify_hash);
    assert_eq!(std::fs::read(blocked_root).unwrap(), b"preserve");
}

#[test]
fn video_mode_changes_cancel_old_workers_and_preserve_selection_and_range() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    session.controller.set_proxy_location(fixture.0.clone());
    let cache = session.controller.proxy_cache.clone().unwrap();
    let control = Arc::new(PlaybackControl::default());
    session.controller.preview_control = Some(Arc::clone(&control));
    session.controller.model.preview_seconds = 2.0;
    session.controller.model.split_in = Some(1.0);
    session.controller.model.split_out = Some(3.0);
    session.controller.model.is_playing = true;
    let generation = session.controller.preview_generation;
    execute(
        &mut session,
        json!({"type":"video_acceleration", "decode":"hardware", "encode":"software"}),
    )
    .unwrap();
    assert!(control.stop.load(Ordering::Relaxed));
    assert!(session.controller.preview_generation > generation);
    assert!(session.controller.model.autoplay_pending);
    assert_eq!(session.controller.model.selected, Some(0));
    assert_eq!(session.controller.model.preview_seconds, 2.0);
    assert_eq!(session.controller.model.split_in, Some(1.0));
    assert_eq!(session.controller.model.split_out, Some(3.0));
    assert!(!Arc::ptr_eq(
        &cache,
        session.controller.proxy_cache.as_ref().unwrap()
    ));
    for invalid in [
        json!({"type":"video_acceleration", "decode":"auto", "encode":"hardware"}),
        json!({"type":"video_acceleration", "decode":"software", "encode":"h264_nvenc"}),
    ] {
        assert!(serde_json::from_value::<Command>(invalid).is_err());
    }
}
#[test]
fn ipc_labels_are_durable_and_leave_source_unchanged() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let id = session
        .controller
        .model
        .tags
        .upsert(TagRule {
            id: 0,
            tree: folder::tagging::TagTree::Category,
            parent: None,
            name: "自然".into(),
            shortcut: None,
            order: 0,
            ignore_short_media: None,
        })
        .unwrap();
    execute(&mut session, json!({"type": "apply_tag", "id": id})).unwrap();
    execute(
        &mut session,
        json!({"type": "manual_date", "value": "20261017"}),
    )
    .unwrap();
    execute(&mut session, json!({"type": "generate_label"})).unwrap();
    let stored = folder::tagging::TagStore::load_project_readonly(
        session.controller.model.tag_path.as_ref().unwrap(),
    )
    .unwrap();
    assert_eq!(
        stored.display_label(std::path::Path::new("source.mp4")),
        Some("20261017_自然_source.mp4")
    );
    assert_eq!(
        std::fs::read(fixture.0.join("source.mp4")).unwrap(),
        b"unchanged fixture source"
    );
    assert_eq!(session.snapshot()["items"][0]["path"], "source.mp4");
}
#[test]
fn ipc_rules_respect_reserved_shortcuts_and_cycles() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let rule = json!({"id": 0, "tree": "category", "parent": null, "name": "Nature", "shortcut": "Ctrl+I", "order": 0, "ignoreShortMedia": null});
    assert!(execute(&mut session, json!({"type": "save_rule", "rule": rule})).is_err());
    assert!(session.controller.model.tags.rules.is_empty());
    let rule = json!({"id": 0, "tree": "category", "parent": null, "name": "Nature", "shortcut": "A", "order": 0, "ignoreShortMedia": true});
    execute(&mut session, json!({"type": "save_rule", "rule": rule})).unwrap();
    let id = session.controller.model.tags.rules[0].id;
    let rule = json!({"id": id, "tree": "category", "parent": id, "name": "Nature", "shortcut": "A", "order": 0, "ignoreShortMedia": true});
    assert!(execute(&mut session, json!({"type": "save_rule", "rule": rule})).is_err());
    assert_eq!(session.controller.model.tags.rules[0].parent, None);
}
#[test]
fn ipc_images_drain_pixels_and_invalidate_changed_indices() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    session.controller.model.preview_image = Some(DecodedImage {
        size: [2, 2],
        rgba: vec![255; 16],
    });
    let (writer, output) = mpsc::sync_channel(16);
    session.send_images(&writer).unwrap();
    let cleared: Value = serde_json::from_slice(&output.recv().unwrap()).unwrap();
    assert!(cleared["dataUrl"].is_null());
    let message: Value = serde_json::from_slice(&output.recv().unwrap()).unwrap();
    assert_eq!(message["event"], "image");
    assert_eq!(message["index"], 0);
    assert_eq!(message["projectGeneration"], session.generation);
    let data = message["dataUrl"]
        .as_str()
        .unwrap()
        .strip_prefix("data:image/jpeg;base64,")
        .unwrap();
    let decoded = image::load_from_memory(
        &base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap(),
    )
    .unwrap();
    assert_eq!((decoded.width(), decoded.height()), (2, 2));
    assert!(
        session
            .controller
            .model
            .preview_image
            .as_ref()
            .unwrap()
            .rgba
            .is_empty()
    );
    session.send_images(&writer).unwrap();
    assert!(output.try_recv().is_err());
    session.controller.model.preview_image = None;
    session.send_images(&writer).unwrap();
    assert!(serde_json::from_slice::<Value>(&output.recv().unwrap()).unwrap()["dataUrl"].is_null());
    let old_generation = session.generation;
    session.controller.model.items.clear();
    session.refresh_identity();
    assert!(session.generation > old_generation);
}
#[test]
fn ipc_snapshot_preserves_tree_order_and_invalid_duration_state() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    session.controller.model.items[0]
        .metadata
        .as_mut()
        .unwrap()
        .duration_seconds = Some(f64::NAN);
    session.controller.pending_probes.insert(
        fixture.0.join("source.mp4"),
        session.controller.model.scan_generation,
    );
    let state = session.snapshot();
    assert!(state["items"][0]["duration"].is_null());
    assert_eq!(state["items"][0]["durationState"], "loading");
    assert_eq!(state["visibleIndices"], json!([0]));
    assert_eq!(state["preferences"]["fileView"], "tree");
    execute(&mut session, json!({"type": "filters", "query": "no match", "tagQuery": "", "dateFrom": "", "dateTo": "", "expectedRevision":state["filterRevision"]})).unwrap();
    assert_eq!(session.snapshot()["visibleIndices"], json!([]));
}

#[test]
fn map_revision_tracks_persisted_edits_and_probe_results_not_playback() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let initial = session.snapshot()["mapRevision"].clone();
    for tick in 1..50 {
        session.controller.model.preview_seconds = f64::from(tick) / 10.0;
        assert_eq!(session.snapshot()["mapRevision"], initial);
    }
    execute(&mut session, json!({"type":"save_rule","rule":{
        "id":0,"tree":"category","parent":null,"name":"Running","shortcut":"A","order":0,"ignoreShortMedia":null
    }})).unwrap();
    let rule_revision = session.snapshot()["mapRevision"].clone();
    assert_ne!(rule_revision, initial);
    let id = session.controller.model.tags.rules[0].id;
    execute(&mut session, json!({"type":"apply_tag","id":id})).unwrap();
    let assigned = session.snapshot()["mapRevision"].clone();
    assert_ne!(assigned, rule_revision);
    // Failed persistence must not publish a change that never reached the model.
    session.controller.model.tag_path = Some(fixture.0.clone());
    session.controller.clear_tag(
        std::path::Path::new("source.mp4"),
        folder::tagging::TagTree::Category,
    );
    assert_eq!(session.snapshot()["mapRevision"], assigned);
    session.controller.model.tag_path = Some(fixture.0.join(".dit-folder/project.lbug"));
    let path = fixture.0.join("source.mp4");
    let generation = session.controller.model.scan_generation;
    let mut metadata = session.controller.model.items[0].metadata.clone().unwrap();
    metadata.duration_seconds = Some(20.0);
    session
        .controller
        .pending_probes
        .insert(path.clone(), generation);
    session
        .controller
        .finish_video_probe(generation, &path, Ok(metadata.clone()));
    let probed = session.snapshot()["mapRevision"].clone();
    assert_ne!(probed, assigned);
    assert_eq!(session.snapshot()["items"][0]["duration"], 20.0);
    session
        .controller
        .finish_video_probe(generation, &path, Ok(metadata));
    assert_eq!(
        session.snapshot()["mapRevision"],
        probed,
        "stale probe ignored"
    );
}
#[test]
fn ipc_dialogs_block_keyboard_transitions() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    execute(&mut session, json!({"type": "dialog", "open": true})).unwrap();
    assert!(execute(&mut session, json!({"type": "step", "forward": true})).is_err());
    assert!(execute(&mut session, json!({"type": "shortcut", "key": "D"})).is_err());
    assert!(fixture.0.join("source.mp4").exists());
    execute(&mut session, json!({"type": "dialog", "open": false})).unwrap();
}

#[test]
fn ipc_export_refuses_existing_source_and_invalid_project_path() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    assert!(
        execute(
            &mut session,
            json!({"type": "export_database", "path": fixture.0.join("source.mp4")})
        )
        .is_err()
    );
    assert_eq!(
        std::fs::read(fixture.0.join("source.mp4")).unwrap(),
        b"unchanged fixture source"
    );
    assert!(
        execute(
            &mut session,
            json!({"type": "open_project", "path": "relative/path"})
        )
        .is_err()
    );
    assert_eq!(
        session.controller.model.project_root.as_ref(),
        Some(&fixture.0)
    );
}
#[test]
fn ipc_output_disconnect_stops_even_when_model_has_not_changed() {
    let fixture = Fixture::new();
    let (_sender, receiver) = mpsc::sync_channel(1);
    let (writer, _output) = mpsc::sync_channel(2);
    assert!(
        run_session(
            receiver,
            &writer,
            &AtomicBool::new(true),
            Ok(fixture.0.join("appearance.json"))
        )
        .unwrap_err()
        .contains("disconnected")
    );
}

#[test]
fn ipc_onboarding_persists_only_on_dismissal_and_preserves_owner_preferences() {
    let fixture = Fixture::new();
    let path = fixture.0.join("appearance.json");
    let mut session = Session::default();
    session.controller.load_appearance(Ok(path.clone()));
    assert_eq!(session.snapshot()["onboardingComplete"], false);
    assert!(!path.exists());
    std::fs::write(
        &path,
        br#"{"version":1,"mode":"dark","language":"en","fullscreen":true}"#,
    )
    .unwrap();
    session.controller.load_appearance(Ok(path.clone()));
    assert_eq!(session.snapshot()["onboardingComplete"], false);
    session
        .execute_scoped(Command::FinishOnboarding, Some(123), &Repaint::default())
        .unwrap();
    assert_eq!(session.snapshot()["onboardingComplete"], true);
    let config = folder::appearance::load_config(&path).unwrap();
    assert!(config.onboarding_complete && config.fullscreen);
    assert_eq!(config.mode, folder::appearance::AppearanceMode::Dark);
    assert_eq!(config.language, folder::appearance::Language::English);
    execute(&mut session, json!({"type":"appearance","mode":"light"})).unwrap();
    execute(&mut session, json!({"type":"language","language":"zh-CN"})).unwrap();
    execute(
        &mut session,
        json!({"type":"fullscreen_default","enabled":false}),
    )
    .unwrap();
    let mut restored = Session::default();
    restored.controller.load_appearance(Ok(path.clone()));
    assert_eq!(restored.snapshot()["onboardingComplete"], true);
    std::fs::write(&path, b"invalid settings").unwrap();
    restored.controller.load_appearance(Ok(path.clone()));
    assert!(execute(&mut restored, json!({"type":"finish_onboarding"})).is_err());
    assert_eq!(restored.snapshot()["onboardingComplete"], false);
    assert_eq!(std::fs::read(path).unwrap(), b"invalid settings");
}

#[test]
fn ipc_onboarding_rejects_installer_arguments_and_invalid_attempts() {
    for command in [
        json!({"type":"install_media_tools"}),
        json!({"type":"install_media_tools","retry":"true"}),
        json!({"type":"install_media_tools","retry":false,"manager":"brew"}),
        json!({"type":"install_media_tools","retry":false,"command":"anything"}),
    ] {
        let line = serde_json::to_vec(&json!({"id":1,"command":command})).unwrap();
        assert!(parse_request(&line).is_err());
    }
    let mut session = Session::default();
    let install = json!({"type":"install_media_tools","retry":false});
    assert!(execute(&mut session, install.clone()).is_err());
    session.controller.model.media_tools_error = Some("missing".into());
    session.controller.model.media_package_manager = Some("port");
    assert!(execute(&mut session, install).is_err());
    session.controller.model.media_package_manager = Some("brew");
    assert!(
        execute(
            &mut session,
            json!({"type":"install_media_tools","retry":true})
        )
        .is_err()
    );
    assert!(session.controller.tools_job.is_none());
}

#[test]
fn ipc_first_snapshot_contains_persisted_appearance() {
    use folder::appearance::{self, AppearanceMode};
    let fixture = Fixture::new();
    let path = fixture.0.join("appearance.json");
    appearance::save(&path, AppearanceMode::Dark).unwrap();
    let (sender, receiver) = mpsc::sync_channel(1);
    sender.send(transport::Input::Eof).unwrap();
    let (writer, output) = mpsc::sync_channel(2);
    run_session(receiver, &writer, &AtomicBool::new(false), Ok(path)).unwrap();
    let first: Value = serde_json::from_slice(&output.recv().unwrap()).unwrap();
    assert_eq!(
        first["state"]["appearance"],
        json!({"mode":"dark","language":"auto","fullscreen":false,"error":null})
    );
    assert!(first["state"]["projectRoot"].is_null());
}

#[test]
fn ipc_appearance_is_global_and_survives_project_settings_and_restart() {
    use folder::appearance::AppearanceMode;
    let fixture = Fixture::new();
    let path = fixture.0.join("global/appearance.json");
    let mut session = Session::default();
    session.controller.load_appearance(Ok(path.clone()));
    assert!(session.controller.model.project_root.is_none());
    assert!(!path.exists());
    // A stale project generation cannot block a global preference change.
    session
        .execute_scoped(
            Command::Appearance {
                mode: AppearanceMode::Dark,
            },
            Some(123),
            &Repaint::default(),
        )
        .unwrap();
    for project in ["first-project", "second-project"] {
        let root = fixture.0.join(project);
        std::fs::create_dir_all(&root).unwrap();
        session.controller.model.project_root = Some(root.clone());
        session.controller.load_project_config();
        assert_eq!(
            session.snapshot()["appearance"],
            json!({"mode":"dark","language":"auto","fullscreen":false,"error":null})
        );
        assert!(!root.join("appearance.json").exists());
    }
    let mut reopened = Session::default();
    reopened.controller.load_appearance(Ok(path));
    assert_eq!(
        reopened.snapshot()["appearance"],
        json!({"mode":"dark","language":"auto","fullscreen":false,"error":null})
    );
    assert!(reopened.controller.model.project_root.is_none());
}

#[test]
fn ipc_preview_audio_is_independent_of_selection_project_and_restart() {
    let fixture = Fixture::new();
    let path = fixture.0.join("appearance.json");
    // A host upgrading from a version-1 file first opens with silent previews.
    std::fs::write(
        &path,
        r#"{"version":1,"mode":"dark","language":"en","fullscreen":true}"#,
    )
    .unwrap();
    let mut session = Session::default();
    session.controller.load_appearance(Ok(path.clone()));
    assert_eq!(
        session.snapshot()["previewAudio"],
        json!({"muted":true,"volume":50})
    );
    assert!(session.controller.model.selected.is_none());
    session
        .execute_scoped(
            Command::PreviewVolume {
                volume: 25.try_into().unwrap(),
            },
            Some(999),
            &Repaint::default(),
        )
        .unwrap();
    assert_eq!(session.controller.model.preview_audio.effective_volume(), 0);
    execute(&mut session, json!({"type":"toggle_preview_mute"})).unwrap();
    assert_eq!(
        session.controller.model.preview_audio.effective_volume(),
        25
    );
    execute(&mut session, json!({"type":"preview_volume","volume":0})).unwrap();
    assert_eq!(
        session.snapshot()["previewAudio"],
        json!({"muted":false,"volume":0})
    );
    execute(&mut session, json!({"type":"preview_volume","volume":100})).unwrap();
    execute(&mut session, json!({"type":"toggle_preview_mute"})).unwrap();
    for project in ["first", "second"] {
        let root = fixture.0.join(project);
        std::fs::create_dir_all(&root).unwrap();
        session.controller.model.project_root = Some(root);
        session.controller.load_project_config();
        assert_eq!(
            session.snapshot()["previewAudio"],
            json!({"muted":true,"volume":100})
        );
    }
    execute(&mut session, json!({"type":"language","language":"auto"})).unwrap();
    let mut reopened = Session::default();
    reopened.controller.load_appearance(Ok(path));
    assert_eq!(
        reopened.snapshot()["previewAudio"],
        json!({"muted":true,"volume":100})
    );
    assert_eq!(
        reopened.snapshot()["appearance"],
        json!({"mode":"dark","language":"auto","fullscreen":true,"error":null})
    );
    execute(&mut reopened, json!({"type":"toggle_preview_mute"})).unwrap();
    assert_eq!(
        reopened.controller.model.preview_audio.effective_volume(),
        100
    );
}

#[test]
fn ipc_preview_audio_validates_levels_and_can_mute_if_the_settings_file_fails() {
    for level in [json!(-1), json!(101), json!(3.5), json!("25"), Value::Null] {
        let request = json!({"id":1,"command":{"type":"preview_volume","volume":level}});
        assert!(parse_request(&serde_json::to_vec(&request).unwrap()).is_err());
    }
    let fixture = Fixture::new();
    let path = fixture.0.join("appearance.json");
    let mut session = Session::default();
    session.controller.load_appearance(Ok(path.clone()));
    execute(&mut session, json!({"type":"toggle_preview_mute"})).unwrap();
    let invalid = r#"{"version":1,"mode":"auto","preview_audio":{"muted":false,"volume":250}}"#;
    std::fs::write(&path, invalid).unwrap();
    assert!(execute(&mut session, json!({"type":"toggle_preview_mute"})).is_err());
    assert_eq!(session.controller.model.preview_audio.effective_volume(), 0);
    assert!(session.controller.model.appearance_error.is_some());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), invalid);
    session.controller.load_appearance(Ok(path));
    assert_eq!(
        session.snapshot()["previewAudio"],
        json!({"muted":true,"volume":50})
    );
}

#[test]
fn ipc_appearance_preserves_invalid_settings_and_keeps_mode_on_save_failure() {
    use folder::appearance::{self, AppearanceMode};
    let fixture = Fixture::new();
    let path = fixture.0.join("appearance.json");
    appearance::save(&path, AppearanceMode::Dark).unwrap();
    let mut session = Session::default();
    session.controller.load_appearance(Ok(path.clone()));
    let future = r#"{"version":2,"mode":"light"}"#;
    std::fs::write(&path, future).unwrap();
    assert!(execute(&mut session, json!({"type":"appearance","mode":"light"})).is_err());
    assert_eq!(
        session.controller.model.appearance_mode,
        AppearanceMode::Dark
    );
    assert!(session.controller.model.appearance_error.is_some());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), future);
    let mut reopened = Session::default();
    reopened.controller.load_appearance(Ok(path.clone()));
    assert_eq!(
        reopened.controller.model.appearance_mode,
        AppearanceMode::Auto
    );
    assert!(reopened.controller.model.appearance_error.is_some());
    assert!(execute(&mut reopened, json!({"type":"appearance","mode":"auto"})).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), future);
    // A non-file destination fails without changing the last applied mode.
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(execute(&mut session, json!({"type":"appearance","mode":"light"})).is_err());
    assert_eq!(
        session.controller.model.appearance_mode,
        AppearanceMode::Dark
    );
    std::fs::remove_dir(&path).unwrap();
    execute(&mut session, json!({"type":"appearance","mode":"light"})).unwrap();
    assert_eq!(
        session.controller.model.appearance_mode,
        AppearanceMode::Light
    );
    assert!(session.controller.model.appearance_error.is_none());
}

#[test]
fn ipc_appearance_protocol_rejects_unknown_modes() {
    for mode in ["system", "Dark", "", "unknown"] {
        let request = json!({"id":1,"command":{"type":"appearance","mode":mode}});
        assert!(parse_request(&serde_json::to_vec(&request).unwrap()).is_err());
    }
}

#[test]
fn ipc_fullscreen_publishes_save_errors_without_changing_the_last_preference() {
    use folder::appearance;
    let fixture = Fixture::new();
    let path = fixture.0.join("appearance.json");
    appearance::save_fullscreen(&path, true).unwrap();
    let mut session = Session::default();
    session.controller.load_appearance(Ok(path.clone()));
    let future = r#"{"version":2,"mode":"light"}"#;
    std::fs::write(&path, future).unwrap();
    let error = execute(
        &mut session,
        json!({"type":"fullscreen_default","enabled":false}),
    )
    .unwrap_err();
    assert_eq!(session.snapshot()["appearance"]["fullscreen"], true);
    assert_eq!(session.snapshot()["appearance"]["error"], error);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), future);

    // A failed write also publishes an error, and a later successful save clears it.
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    let error = execute(
        &mut session,
        json!({"type":"fullscreen_default","enabled":false}),
    )
    .unwrap_err();
    assert_eq!(session.snapshot()["appearance"]["fullscreen"], true);
    assert_eq!(session.snapshot()["appearance"]["error"], error);
    std::fs::remove_dir(&path).unwrap();
    execute(
        &mut session,
        json!({"type":"fullscreen_default","enabled":false}),
    )
    .unwrap();
    assert_eq!(session.snapshot()["appearance"]["fullscreen"], false);
    assert!(session.snapshot()["appearance"]["error"].is_null());
    assert!(!appearance::load_config(&path).unwrap().fullscreen);
}

#[test]
fn ipc_language_is_global_persisted_and_preserved_by_appearance_changes() {
    use folder::appearance::{self, AppearanceMode, Language};
    let fixture = Fixture::new();
    let path = fixture.0.join("global/appearance.json");
    let mut session = Session::default();
    session.controller.load_appearance(Ok(path.clone()));
    assert_eq!(session.snapshot()["appearance"]["language"], "auto");
    session
        .execute_scoped(
            Command::Language {
                language: Language::English,
            },
            Some(9999),
            &Repaint::default(),
        )
        .unwrap();
    execute(&mut session, json!({"type":"appearance","mode":"dark"})).unwrap();
    assert_eq!(
        session.snapshot()["appearance"],
        json!({"mode":"dark","language":"en","fullscreen":false,"error":null})
    );
    let saved = appearance::load_config(&path).unwrap();
    assert_eq!(saved.mode, AppearanceMode::Dark);
    assert_eq!(saved.language, Language::English);
    for project in ["project-one", "project-two"] {
        let root = fixture.0.join(project);
        std::fs::create_dir_all(&root).unwrap();
        session.controller.model.project_root = Some(root.clone());
        session.controller.load_project_config();
        assert_eq!(session.snapshot()["appearance"]["language"], "en");
        assert!(!root.join("appearance.json").exists());
    }
    let mut reopened = Session::default();
    reopened.controller.load_appearance(Ok(path.clone()));
    assert_eq!(
        reopened.snapshot()["appearance"],
        json!({"mode":"dark","language":"en","fullscreen":false,"error":null})
    );
    let invalid = r#"{"version":1,"mode":"dark","language":"invalid"}"#;
    std::fs::write(&path, invalid).unwrap();
    assert!(execute(&mut reopened, json!({"type":"language","language":"zh-CN"})).is_err());
    assert_eq!(reopened.controller.model.language, Language::English);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), invalid);
    assert!(reopened.controller.model.appearance_error.is_some());
}

#[test]
fn ipc_language_rejects_unsupported_or_malformed_values() {
    for language in [
        json!("fr"),
        json!("en-US"),
        json!("zh"),
        json!(""),
        json!(null),
        json!(1),
    ] {
        let request = json!({"id":1,"command":{"type":"language","language":language}});
        assert!(parse_request(&serde_json::to_vec(&request).unwrap()).is_err());
    }
    for language in ["auto", "zh-CN", "en"] {
        let request = json!({"id":1,"command":{"type":"language","language":language}});
        assert!(parse_request(&serde_json::to_vec(&request).unwrap()).is_ok());
    }
}

#[test]
fn ipc_completed_rescan_invalidates_thumbnails_even_with_same_paths() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    session.controller.model.scanning = true;
    session.controller.model.scan_generation += 1;
    session.refresh_identity();
    let during_scan = session.generation;
    session.controller.model.scanning = false;
    session.refresh_identity();
    assert!(session.generation > during_scan);
}

#[test]
fn ipc_retains_acknowledged_thumbnails_until_controller_accepts_them() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let repaint = Repaint::default();
    // Occupy the controller's bounded pending capacity without spawning work.
    for index in 0..512 {
        session
            .controller
            .pending_thumbnails
            .insert(fixture.0.join(format!("pending-{index}.mp4")));
    }
    execute(&mut session, json!({"type": "thumbnails", "indices": [0]})).unwrap();
    session.submit_thumbnail_requests(&repaint);
    assert_eq!(session.thumbnail_queue.front(), Some(&0));
    session.controller.pending_thumbnails.clear();
    session.submit_thumbnail_requests(&repaint);
    assert!(session.thumbnail_queue.is_empty());
    assert!(
        session
            .controller
            .pending_thumbnails
            .contains(&fixture.0.join("source.mp4"))
    );
}

#[test]
fn ipc_large_project_keeps_all_unique_acknowledged_thumbnail_requests() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let template = session.controller.model.items[0].clone();
    session.controller.model.items = (0..640)
        .map(|index| folder::MediaItem {
            relative_path: PathBuf::from(format!("{index}.mp4")),
            absolute_path: fixture.0.join(format!("{index}.mp4")),
            ..template.clone()
        })
        .collect();
    session.refresh_identity();
    for first in (0..640).step_by(128) {
        let indices: Vec<_> = (first..first + 128).collect();
        execute(
            &mut session,
            json!({"type": "thumbnails", "indices": indices}),
        )
        .unwrap();
    }
    execute(
        &mut session,
        json!({"type": "thumbnails", "indices": [0, 127, 512, 639]}),
    )
    .unwrap();
    assert_eq!(
        session.thumbnail_queue.iter().copied().collect::<Vec<_>>(),
        (0..640).collect::<Vec<_>>()
    );
}

#[cfg(unix)]
#[test]
fn ipc_path_components_preserve_literal_backslashes() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    session.controller.model.items[0].relative_path = PathBuf::from(r"shoot/folder\name.mp4");
    assert_eq!(
        session.snapshot()["items"][0]["pathComponents"],
        json!(["shoot", r"folder\name.mp4"])
    );
}

#[test]
fn ipc_preview_clear_retries_after_output_backpressure() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let (writer, output) = mpsc::sync_channel(1);
    writer.send(vec![0]).unwrap();
    session.send_images(&writer).unwrap();
    assert_eq!(session.preview_identity, None);
    output.recv().unwrap();
    session.send_images(&writer).unwrap();
    let cleared: Value = serde_json::from_slice(&output.recv().unwrap()).unwrap();
    assert!(cleared["dataUrl"].is_null());
    assert_eq!(session.preview_identity, session.current_preview_identity());
}

#[test]
fn ipc_stale_browser_generation_cannot_select_or_trash_current_media() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let earlier = session.generation;
    session.controller.model.scanning = true;
    session.controller.model.scan_generation += 1;
    session.refresh_identity();
    session.controller.model.scanning = false;
    session.refresh_identity();
    assert!(
        session
            .execute_scoped(
                Command::Select {
                    index: 0,
                    preview_paused: false
                },
                Some(earlier),
                &Repaint::default()
            )
            .is_err()
    );
    assert!(
        session
            .execute_scoped(Command::Trash, Some(earlier), &Repaint::default())
            .is_err()
    );
    assert_eq!(
        std::fs::read(fixture.0.join("source.mp4")).unwrap(),
        b"unchanged fixture source"
    );
    assert_eq!(session.controller.model.selected, Some(0));
    assert!(
        session
            .execute_scoped(
                Command::Snapshot,
                Some(session.generation),
                &Repaint::default()
            )
            .is_ok()
    );
    let request =
        parse_request(br#"{"id":1,"expectedGeneration":7,"command":{"type":"snapshot"}}"#).unwrap();
    assert_eq!(request.expected_generation, Some(7));
}

#[test]
fn ipc_stale_selection_cannot_change_another_sources_metadata_or_range() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let mut other = session.controller.model.items[0].clone();
    other.relative_path = PathBuf::from("other.mp4");
    other.absolute_path = fixture.0.join("other.mp4");
    std::fs::write(&other.absolute_path, b"second unchanged source").unwrap();
    session.controller.model.items.push(other);
    session.refresh_identity();
    let generation = session.generation;
    let guard = Some(protocol::SelectionGuard { index: Some(0) });
    session.controller.model.selected = Some(1);
    for command in [
        Command::ManualDate {
            value: "20261031".into(),
        },
        Command::Mark { mark_in: true },
        Command::Trash,
    ] {
        assert!(
            session
                .execute_guarded(command, Some(generation), guard, &Repaint::default())
                .unwrap_err()
                .contains("所选素材已改变")
        );
    }
    assert_eq!(session.generation, generation);
    assert_eq!(session.controller.model.selected, Some(1));
    assert!(session.snapshot()["items"][1]["manualDate"].is_null());
    assert!(session.snapshot()["preview"]["splitIn"].is_null());
    assert_eq!(
        std::fs::read(fixture.0.join("other.mp4")).unwrap(),
        b"second unchanged source"
    );
    assert!(!session.controller.model.tag_path.as_ref().unwrap().exists());
    session
        .execute_guarded(
            Command::Snapshot,
            Some(generation),
            Some(protocol::SelectionGuard { index: Some(1) }),
            &Repaint::default(),
        )
        .unwrap();
}

#[test]
fn ipc_selection_guard_distinguishes_no_selection_from_no_guard() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let request = parse_request(
        br#"{"id":1,"expectedSelection":{"index":null},"command":{"type":"snapshot"}}"#,
    )
    .unwrap();
    assert!(
        session
            .execute_guarded(
                request.command,
                None,
                request.expected_selection,
                &Repaint::default()
            )
            .is_err()
    );
    session.controller.model.selected = None;
    session
        .execute_guarded(
            Command::Snapshot,
            None,
            Some(protocol::SelectionGuard { index: None }),
            &Repaint::default(),
        )
        .unwrap();
    session
        .execute_guarded(Command::Snapshot, None, None, &Repaint::default())
        .unwrap();
    for invalid in [
        json!({"index": -1}),
        json!({"index": 0.5}),
        json!({"index": 0, "path": "other.mp4"}),
        json!(0),
    ] {
        assert!(
            parse_request(
                &serde_json::to_vec(&json!({
                    "id": 1, "command": {"type": "snapshot"}, "expectedSelection": invalid,
                }))
                .unwrap()
            )
            .is_err()
        );
    }
}

#[test]
fn ipc_modifier_shortcuts_save_and_apply_without_changing_capitalization() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    for (index, shortcut) in [
        "Ctrl+A",
        "Alt+2",
        "Shift+3",
        "Cmd+4",
        "Ctrl+Alt+Shift+Cmd+5",
    ]
    .iter()
    .enumerate()
    {
        let rule = json!({"id": 0, "tree": "category", "parent": null, "name": format!("Tag {index}"), "shortcut": format!(" {shortcut} "), "order": index, "ignoreShortMedia": null});
        execute(&mut session, json!({"type": "save_rule", "rule": rule})).unwrap();
        let saved = session.controller.model.tags.rules.last().unwrap();
        assert_eq!(saved.shortcut.as_deref(), Some(*shortcut));
        let id = saved.id;
        execute(&mut session, json!({"type": "shortcut", "key": shortcut})).unwrap();
        assert_eq!(
            session.controller.model.tags.marks[std::path::Path::new("source.mp4")].category,
            vec![id]
        );
        let persisted = folder::tagging::TagStore::load_project_readonly(
            session.controller.model.tag_path.as_ref().unwrap(),
        )
        .unwrap();
        assert_eq!(persisted.shortcut_target(shortcut), Some(id));
        assert_eq!(
            persisted.marks[std::path::Path::new("source.mp4")].category,
            vec![id]
        );
    }
    let before = session.controller.model.tags.marks.clone();
    for invalid in ["CTRL+A", "Ctrl+Ctrl+A", "Ctrl+", "Ctrl+Space", "a"] {
        assert!(execute(&mut session, json!({"type": "shortcut", "key": invalid})).is_err());
    }
    assert_eq!(session.controller.model.tags.marks, before);
}

#[test]
fn classification_toggles_only_matching_endpoints_and_keeps_the_selected_media() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let mut save = |tree: &str, name: &str, parent: Option<u64>, key: &str| {
        execute(&mut session, json!({"type":"save_rule","rule":{
            "id":0,"tree":tree,"parent":parent,"name":name,"shortcut":key,"order":0,"ignoreShortMedia":null
        }})).unwrap();
        session
            .controller
            .model
            .tags
            .rules
            .iter()
            .find(|r| r.name == name)
            .unwrap()
            .id
    };
    let parent = save("category", "Sport", None, "S");
    let child = save("category", "Race", Some(parent), "R");
    let shot = save("shot", "Wide", None, "S");

    execute(
        &mut session,
        json!({"type":"apply_tag","id":child,"toggle":true}),
    )
    .unwrap();
    assert_eq!(
        session.snapshot()["items"][0]["category"],
        json!([parent, child])
    );
    // An ancestor displayed in the assigned path is available as a new endpoint.
    execute(
        &mut session,
        json!({"type":"shortcut","tree":"category","key":"S"}),
    )
    .unwrap();
    assert_eq!(session.snapshot()["items"][0]["category"], json!([parent]));
    execute(&mut session, json!({"type":"apply_tag","id":parent})).unwrap();
    assert_eq!(session.snapshot()["items"][0]["category"], json!([parent]));

    let before = session.snapshot()["items"][0]["assignments"].clone();
    assert!(
        execute(
            &mut session,
            json!({"type":"apply_tags","ids":[parent,999],"toggle":true})
        )
        .is_err()
    );
    assert_eq!(session.snapshot()["items"][0]["assignments"], before);
    execute(
        &mut session,
        json!({"type":"apply_tags","ids":[parent,shot],"toggle":true}),
    )
    .unwrap();
    let item = session.snapshot()["items"][0].clone();
    assert_eq!(item["category"], json!([]));
    assert_eq!(item["shot"], json!([shot]));
    execute(
        &mut session,
        json!({"type":"shortcut","tree":"shot","key":"S"}),
    )
    .unwrap();
    assert_eq!(session.snapshot()["items"][0]["shot"], json!([]));
    assert_eq!(session.controller.model.selected, Some(0));
    let saved = folder::tagging::TagStore::load_project_readonly(
        session.controller.model.tag_path.as_ref().unwrap(),
    )
    .unwrap();
    assert!(
        saved
            .marks
            .get(std::path::Path::new("source.mp4"))
            .is_none_or(|mark| mark.category.is_empty() && mark.shot.is_empty())
    );
}

#[test]
fn map_reclassification_validates_the_entire_branch_before_persisting_it() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    for (tree, name) in [("category", "Track"), ("shot", "Close-up")] {
        execute(&mut session, json!({"type":"save_rule", "rule":{
            "id":0, "tree":tree, "parent":null, "name":name, "shortcut":null, "order":0, "ignoreShortMedia":null
        }})).unwrap();
    }
    let ids: Vec<_> = session
        .controller
        .model
        .tags
        .rules
        .iter()
        .map(|r| r.id)
        .collect();
    let drop = |session: &Session, assignments: Value| {
        json!({
            "type":"map_reclassify", "projectGeneration":session.generation, "index":0,
            "mediaId":session.snapshot()["items"][0]["mediaId"],
            "expectedRevision":session.snapshot()["mapRevision"], "assignments":assignments,
        })
    };
    // Address the dragged video independently of the shared preview selection.
    session.controller.model.selected = None;
    let assign = drop(&session, json!([["category", ids[0]], ["shot", ids[1]]]));
    execute(&mut session, assign.clone()).unwrap();
    assert!(session.controller.model.selected.is_none());
    assert!(execute(&mut session, assign).is_err());
    let clear = drop(&session, json!([["category", null]]));
    for invalid in [
        ("assignments", json!([["category", null], ["shot", ids[0]]])),
        (
            "assignments",
            json!([["category", null], ["category", ids[0]]]),
        ),
        ("assignments", json!([["dimension:12", null]])),
        ("mediaId", json!(999)),
        ("projectGeneration", json!(session.generation + 1)),
    ] {
        let mut rejected = clear.clone();
        rejected[invalid.0] = invalid.1;
        assert!(execute(&mut session, rejected).is_err());
        assert_eq!(session.snapshot()["items"][0]["category"], json!([ids[0]]));
        assert_eq!(clear["expectedRevision"], session.snapshot()["mapRevision"]);
    }
    execute(&mut session, clear).unwrap();
    let persisted = folder::tagging::TagStore::load_project_readonly(
        session.controller.model.tag_path.as_ref().unwrap(),
    )
    .unwrap();
    let mark = &persisted.marks[std::path::Path::new("source.mp4")];
    assert!(mark.category.is_empty());
    assert_eq!(mark.shot, vec![ids[1]]);
    assert_eq!(
        std::fs::read(fixture.0.join("source.mp4")).unwrap(),
        b"unchanged fixture source"
    );
}

#[test]
fn shared_shortcut_marks_category_and_shot_in_one_save() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    for (tree, name) in [("category", "Wedding"), ("shot", "Wide")] {
        execute(&mut session, json!({"type":"save_rule","rule":{
            "id":0,"tree":tree,"parent":null,"name":name,"shortcut":"A+B","order":0,"ignoreShortMedia":null
        }})).unwrap();
    }
    let ids: Vec<_> = session
        .controller
        .model
        .tags
        .rules
        .iter()
        .map(|rule| rule.id)
        .collect();
    execute(&mut session, json!({"type":"apply_tags","ids":ids})).unwrap();
    let mark = &session.controller.model.tags.marks[std::path::Path::new("source.mp4")];
    assert_eq!(mark.category, vec![ids[0]]);
    assert_eq!(mark.shot, vec![ids[1]]);
    let persisted = folder::tagging::TagStore::load_project_readonly(
        session.controller.model.tag_path.as_ref().unwrap(),
    )
    .unwrap();
    assert_eq!(persisted.marks[std::path::Path::new("source.mp4")], *mark);
    assert!(
        execute(
            &mut session,
            json!({"type":"apply_tags","ids":[ids[0],ids[0]]})
        )
        .is_err()
    );
    assert!(
        execute(
            &mut session,
            json!({"type":"apply_tags","ids":[ids[0],999]})
        )
        .is_err()
    );
}

#[test]
fn ipc_playback_speed_validates_persists_and_reports_project_preference() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    assert_eq!(session.snapshot()["preferences"]["playbackSpeed"], 1.0);
    session.controller.model.preview_seconds = 3.5;
    execute(
        &mut session,
        json!({"type": "playback_speed", "speed": 0.5}),
    )
    .unwrap();
    assert_eq!(session.snapshot()["preferences"]["playbackSpeed"], 0.5);
    assert_eq!(
        ProjectConfig::load(&fixture.0)
            .unwrap()
            .playback_speed
            .multiplier(),
        0.5
    );
    assert_eq!(session.controller.model.preview_seconds, 3.5);
    for invalid in [-1.0, 0.0, 3.0, 4.5] {
        assert!(
            execute(
                &mut session,
                json!({"type": "playback_speed", "speed": invalid})
            )
            .is_err()
        );
    }
    assert_eq!(session.snapshot()["preferences"]["playbackSpeed"], 0.5);
    let mut no_project = Session::default();
    assert!(
        execute(
            &mut no_project,
            json!({"type": "playback_speed", "speed": 2.0})
        )
        .is_err()
    );
}

#[test]
fn ipc_source_tape_seek_requires_current_revision_and_exposes_aggregate_state() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let initial = session.snapshot();
    assert_eq!(initial["preferences"]["playbackMode"], "clip");
    assert_eq!(initial["sourceTape"]["duration"], 10.0);
    assert_eq!(initial["sourceTape"]["segments"][0]["index"], 0);
    let revision = initial["sourceTape"]["revision"].as_str().unwrap();
    assert!(
        execute(
            &mut session,
            json!({"type":"source_tape_seek", "seconds": 2.0, "revision":revision})
        )
        .is_err()
    );
    execute(
        &mut session,
        json!({"type":"playback_mode", "mode":"source_tape"}),
    )
    .unwrap();
    execute(
        &mut session,
        json!({"type":"source_tape_seek", "seconds": 2.5, "revision":revision}),
    )
    .unwrap();
    assert_eq!(session.snapshot()["sourceTape"]["seconds"], 2.5);
    assert!(!session.controller.model.is_playing);
    session.controller.model.items[0]
        .metadata
        .as_mut()
        .unwrap()
        .duration_seconds = Some(8.0);
    assert!(
        execute(
            &mut session,
            json!({"type":"source_tape_seek", "seconds":1.0, "revision":revision})
        )
        .unwrap_err()
        .contains("源磁带已更新")
    );
    assert_eq!(session.controller.model.preview_seconds, 2.5);
    assert!(
        parse_request(br#"{"id":1,"command":{"type":"source_tape_seek","seconds":2.0}}"#).is_err()
    );
    assert!(
        parse_request(br#"{"id":1,"command":{"type":"playback_mode","mode":"unknown"}}"#).is_err()
    );
}

#[test]
fn ipc_source_tape_rejects_seek_after_pre_epoch_modification_change() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    session.controller.model.preferences.playback_mode =
        folder::preferences::PlaybackMode::SourceTape;
    session.controller.model.preview_seconds = 2.5;
    // Keep this subsecond change representable by Windows SystemTime too.
    session.controller.model.items[0].modified =
        Some(SystemTime::UNIX_EPOCH - std::time::Duration::from_millis(10_007));
    let revision = session.controller.model.source_tape().revision;

    session.controller.model.items[0].modified =
        Some(SystemTime::UNIX_EPOCH - std::time::Duration::from_millis(10_008));
    assert!(
        execute(
            &mut session,
            json!({"type":"source_tape_seek", "seconds":1.0, "revision":revision})
        )
        .unwrap_err()
        .contains("源磁带已更新")
    );
    assert_eq!(session.controller.model.selected, Some(0));
    assert_eq!(session.controller.model.preview_seconds, 2.5);
    assert!(!session.controller.model.is_playing);
    assert_ne!(session.controller.model.source_tape().revision, revision);
}

#[test]
fn map_entry_and_selection_pause_without_changing_the_autoplay_preference() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    session.controller.model.preferences.autoplay = true;
    session.controller.model.preview_seconds = 2.0;
    session.controller.model.split_in = Some(1.0);
    session.controller.model.is_playing = true;
    session.controller.model.autoplay_pending = true;
    for _ in 0..2 {
        execute(&mut session, json!({"type":"pause_preview"})).unwrap();
        let model = &session.controller.model;
        assert!(!model.is_playing && !model.autoplay_pending);
        assert_eq!(model.preview_seconds, 2.0);
        assert_eq!(model.split_in, Some(1.0));
    }

    let mut second = session.controller.model.items[0].clone();
    second.relative_path = "other.mp4".into();
    second.absolute_path = fixture.0.join(&second.relative_path);
    session.controller.model.items.push(second);
    execute(
        &mut session,
        json!({"type":"select","index":1,"previewPaused":true}),
    )
    .unwrap();
    session.controller.update_preview(&Repaint::default());
    assert_eq!(session.controller.model.selected, Some(1));
    assert!(!session.controller.model.autoplay_pending);
    assert!(!session.controller.model.is_playing);
    assert!(session.controller.model.preferences.autoplay);
    execute(&mut session, json!({"type":"select","index":0})).unwrap();
    assert!(session.controller.model.autoplay_pending);
}

#[test]
fn ipc_source_tape_can_start_without_selection_and_pause_after_filters_remove_every_video() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    execute(
        &mut session,
        json!({"type":"playback_mode", "mode":"source_tape"}),
    )
    .unwrap();
    session.controller.model.selected = None;
    session.controller.model.preview_path = None;
    execute(&mut session, json!({"type":"toggle_playback"})).unwrap();
    assert_eq!(session.controller.model.selected, Some(0));
    assert!(session.controller.model.autoplay_pending);
    session.controller.model.autoplay_pending = false;
    session.controller.model.is_playing = true;
    session.controller.model.query = "exclude-all-videos".into();
    assert_eq!(session.snapshot()["sourceTape"]["duration"], 0.0);
    assert!(session.snapshot()["sourceTape"]["seconds"].is_null());
    execute(&mut session, json!({"type":"toggle_playback"})).unwrap();
    assert!(!session.controller.model.is_playing);
    assert!(execute(&mut session, json!({"type":"toggle_playback"})).is_err());
}

#[test]
fn ipc_filters_require_a_baseline_and_reject_stale_updates_atomically() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let stale_revision = session.controller.model.filter_revision();
    execute(
        &mut session,
        json!({"type":"filters", "query":"source", "tagQuery":"", "dateFrom":"", "dateTo":"", "expectedRevision":stale_revision}),
    )
    .unwrap();
    let baseline = session.snapshot();
    let proposal = json!({"type":"filters", "query":"replacement", "tagQuery":"Nature", "dateFrom":"20260101", "dateTo":"20261231", "advanced":{"durationMin":1}});
    for guard in [
        None,
        Some(Value::Null),
        Some(json!(1)),
        Some(json!("")),
        Some(json!(stale_revision)),
    ] {
        let mut command = proposal.clone();
        if let Some(guard) = guard {
            command["expectedRevision"] = guard;
        }
        let request = json!({"id":1,"command":command});
        let result = parse_request(&serde_json::to_vec(&request).unwrap())
            .map_err(|(_, error)| error)
            .and_then(|request| session.execute(request.command, &Repaint::default()));
        assert!(
            result.is_err(),
            "accepted an unguarded or stale filter: {request}"
        );
        assert_eq!(session.snapshot(), baseline);
    }
    let mut current = proposal;
    current["expectedRevision"] = baseline["filterRevision"].clone();
    execute(&mut session, current).unwrap();
    let applied = session.snapshot();
    assert_eq!(applied["filters"]["query"], "replacement");
    assert_eq!(applied["filters"]["tagQuery"], "Nature");
    assert_eq!(applied["filters"]["advanced"]["durationMin"], 1.0);
    assert_ne!(applied["filterRevision"], baseline["filterRevision"]);
    assert_eq!(applied["selected"], baseline["selected"]);
}

#[test]
fn ipc_advanced_filters_defaults_and_atomic_validation_preserve_sources_and_selection() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let original = session.snapshot();
    assert_eq!(
        original["filters"]["advanced"],
        json!({
            "mediaType":"all", "durationMin":null, "durationMax":null,
            "durationMinExclusive":false, "durationMaxExclusive":false,
            "resolution":"all", "frameRateMin":null, "frameRateMax":null,
            "frameRateMinExclusive":false, "frameRateMaxExclusive":false,
            "videoCodec":"", "audio":"all", "classification":"all"
        })
    );
    let revision = original["filterRevision"].as_str().unwrap();
    assert_eq!(revision.len(), 64);
    // Advanced filters may be omitted, but every wire edit needs its baseline.
    execute(
        &mut session,
        json!({"type":"filters", "query":"source", "tagQuery":"", "dateFrom":"", "dateTo":"", "expectedRevision":revision}),
    )
    .unwrap();
    let baseline = session.snapshot();
    for advanced in [
        json!({"durationMin":-1}),
        json!({"durationMin":11,"durationMax":10}),
        json!({"frameRateMin":30,"frameRateMax":24}),
        json!({"durationMinExclusive":true}),
        json!({"durationMin":10,"durationMax":10,"durationMaxExclusive":true}),
        json!({"frameRateMin":24,"frameRateMax":24,"frameRateMinExclusive":true}),
        json!({"videoCodec":"x".repeat(129)}),
    ] {
        assert!(execute(&mut session, json!({"type":"filters", "query":"replaced", "tagQuery":"new", "dateFrom":"20260101", "dateTo":"20261231", "advanced":advanced, "expectedRevision":baseline["filterRevision"]})).is_err());
        let after = session.snapshot();
        assert_eq!(after["filters"], baseline["filters"]);
        assert_eq!(after["filterRevision"], baseline["filterRevision"]);
    }
    assert!(execute(&mut session, json!({"type":"filters", "query":"stale", "tagQuery":"", "dateFrom":"", "dateTo":"", "expectedRevision":revision})).unwrap_err().contains("筛选条件已在其他窗口更新"));
    execute(&mut session, json!({"type":"filters", "query":"", "tagQuery":"", "dateFrom":"", "dateTo":"", "advanced":{"durationMin":11}, "expectedRevision":baseline["filterRevision"]})).unwrap();
    let filtered = session.snapshot();
    assert!(filtered["visibleIndices"].as_array().unwrap().is_empty());
    assert_eq!(filtered["sourceTape"]["duration"], 0.0);
    assert_ne!(
        filtered["sourceTape"]["revision"],
        original["sourceTape"]["revision"]
    );
    assert_eq!(session.controller.model.selected, Some(0));
    assert_eq!(
        session.controller.model.items[0].relative_path,
        PathBuf::from("source.mp4")
    );
    assert_eq!(
        std::fs::read(fixture.0.join("source.mp4")).unwrap(),
        b"unchanged fixture source"
    );
    assert!(!fixture.0.join(".dit-folder/project.lbug").exists());
}

#[test]
fn ipc_advanced_filters_reject_unknown_enums_fields_and_wrong_numeric_types() {
    let revision = crate::model::AppModel::default().filter_revision();
    for advanced in [
        json!({"mediaType":"audio"}),
        json!({"resolution":"4k"}),
        json!({"audio":"unknown"}),
        json!({"classification":"tagged"}),
        json!({"durationMin":"10"}),
        json!({"frameRateMax":"NaN"}),
        json!({"unsupported":true}),
    ] {
        let request = json!({"id":1, "command":{"type":"filters", "query":"", "tagQuery":"", "dateFrom":"", "dateTo":"", "advanced":advanced, "expectedRevision":revision}});
        assert!(
            parse_request(&serde_json::to_vec(&request).unwrap()).is_err(),
            "accepted {request}"
        );
    }
}

#[test]
fn ipc_filter_expression_validates_atomically_and_omits_absent_expression() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    assert!(session.snapshot()["filters"].get("expression").is_none());
    let revision = session.controller.model.filter_revision();
    let expression = json!({"op":"or", "children":[
        {"op":"filter","filters":{"query":"source"}},
        {"op":"filter","filters":{"advanced":{"mediaType":"image"}}}
    ]});
    execute(&mut session, json!({"type":"filters","query":"","tagQuery":"","dateFrom":"","dateTo":"","expression":expression,"expectedRevision":revision})).unwrap();
    let baseline = session.snapshot();
    assert_eq!(
        baseline["filters"]["expression"],
        serde_json::to_value(&session.controller.model.filter_expression).unwrap()
    );
    assert_eq!(baseline["visibleIndices"], json!([0]));
    for invalid in [
        json!({"op":"and","children":[]}),
        json!({"op":"or","children":[{"op":"filter","filters":{}}]}),
        json!({"op":"filter","filters":{"query":"x".repeat(2049)}}),
        json!({"op":"not","expr":{"op":"filter","filters":{"advanced":{"durationMin":-1}}}}),
        json!({"op":"not","expr":{"op":"filter","filters":{"dateFrom":"20261301"}}}),
        json!({"op":"filter","filters":{"dateFrom":"20260102","dateTo":"20260101"}}),
        json!({"op":"filter","filters":{"dateTo":"20260230"}}),
    ] {
        assert!(execute(&mut session, json!({"type":"filters","query":"","tagQuery":"","dateFrom":"","dateTo":"","expression":invalid,"expectedRevision":baseline["filterRevision"]})).is_err());
        assert_eq!(session.snapshot()["filters"], baseline["filters"]);
        assert_eq!(
            session.snapshot()["filterRevision"],
            baseline["filterRevision"]
        );
    }
    for changes in [
        json!({"query":"source"}),
        json!({"tagQuery":"Nature"}),
        json!({"dateFrom":"20260101"}),
        json!({"advanced":{"durationMin":0}}),
    ] {
        let mut command = json!({"type":"filters","query":"","tagQuery":"","dateFrom":"","dateTo":"","expression":expression,"expectedRevision":baseline["filterRevision"]});
        command
            .as_object_mut()
            .unwrap()
            .extend(changes.as_object().unwrap().clone());
        assert!(
            execute(&mut session, command)
                .unwrap_err()
                .contains("普通筛选条件必须为空")
        );
        assert_eq!(session.snapshot()["filters"], baseline["filters"]);
    }
    execute(&mut session, json!({"type":"filters","query":"","tagQuery":"","dateFrom":"","dateTo":"","expectedRevision":baseline["filterRevision"]})).unwrap();
    assert!(session.snapshot()["filters"].get("expression").is_none());
    assert_eq!(
        std::fs::read(fixture.0.join("source.mp4")).unwrap(),
        b"unchanged fixture source"
    );
    assert!(!fixture.0.join(".dit-folder/project.lbug").exists());
}

#[test]
fn ipc_filter_expression_rejects_untyped_leaves_and_nested_criteria_expressions() {
    let revision = crate::model::AppModel::default().filter_revision();
    for expression in [
        json!({"op":"tag","value":"Nature"}),
        json!({"op":"filter","filters":{"expression":{"op":"filter","filters":{}}}}),
        json!({"op":"filter","filters":{"advanced":{"mediaType":"invalid"}}}),
        json!({"op":"not","children":[]}),
        json!({"op":"or","children":[],"extra":true}),
    ] {
        let request = json!({"id":1,"command":{"type":"filters","query":"","tagQuery":"","dateFrom":"","dateTo":"","expression":expression,"expectedRevision":revision}});
        assert!(
            parse_request(&serde_json::to_vec(&request).unwrap()).is_err(),
            "accepted {request}"
        );
    }
}

#[test]
fn ipc_filter_expression_ingress_enforces_depth_and_node_boundaries_atomically() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let leaf = json!({"op":"filter","filters":{"query":"source"}});
    let mut at_depth_limit = leaf.clone();
    for _ in 0..7 {
        at_depth_limit = json!({"op":"not","expr":at_depth_limit});
    }
    let at_node_limit = json!({"op":"or","children":vec![leaf.clone(); 63]});
    for valid in [at_depth_limit.clone(), at_node_limit] {
        let revision = session.controller.model.filter_revision();
        execute(&mut session, json!({"type":"filters","query":"","tagQuery":"","dateFrom":"","dateTo":"","expression":valid,"expectedRevision":revision})).unwrap();
    }
    let baseline = session.snapshot();
    for invalid in [
        json!({"op":"not","expr":at_depth_limit}),
        json!({"op":"or","children":vec![leaf; 64]}),
    ] {
        let error = execute(&mut session, json!({"type":"filters","query":"","tagQuery":"","dateFrom":"","dateTo":"","expression":invalid,"expectedRevision":baseline["filterRevision"]})).unwrap_err();
        assert!(error.contains("64") && error.contains("8"), "{error}");
        let after = session.snapshot();
        assert_eq!(after["filters"], baseline["filters"]);
        assert_eq!(after["filterRevision"], baseline["filterRevision"]);
    }
}

#[test]
fn ipc_json_preparse_rejects_deep_expressions_before_typed_deserialization() {
    let revision = crate::model::AppModel::default().filter_revision();
    // Construct raw JSON, so the test itself never recursively builds or drops a
    // 2,000-node Value/FilterExpression before exercising the actual IPC parser.
    let expression = format!(
        "{}{}{}",
        r#"{"op":"not","expr":"#.repeat(2_000),
        r#"{"op":"filter","filters":{}}"#,
        "}".repeat(2_000)
    );
    let request = format!(
        r#"{{"id":1,"command":{{"type":"filters","query":"","tagQuery":"","dateFrom":"","dateTo":"","expectedRevision":"{revision}","expression":{expression}}}}}"#
    );
    let (id, error) = parse_request(request.as_bytes()).unwrap_err();
    assert_eq!(id, 0);
    assert!(error.starts_with("Invalid JSON:"), "{error}");
    assert!(error.contains("recursion limit exceeded"), "{error}");
    let next = parse_request(br#"{"id":2,"command":{"type":"snapshot"}}"#).unwrap();
    assert_eq!(next.id, 2);
    assert!(matches!(next.command, Command::Snapshot));
}
