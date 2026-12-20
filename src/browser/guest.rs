//! Guest responses expose project-relative media data, not host filesystem
//! locations or free-form process/database diagnostics that can contain them.
use serde_json::Value;

pub(super) const HOST_DETAILS: &str = "详细信息请在主机查看";

pub(super) fn command_error(error: &str) -> String {
    match error {
        "共享已停止"
        | "此操作只能由主机执行"
        | "此操作只能通过本地文件对话框执行"
        | "请先完成本地文件选择"
        | "素材列表已更新，请重试此操作"
        | "项目或素材列表已更新，请等待界面刷新后重试"
        | "其他协作者已更新工作区，请等待界面刷新后重试"
        | "筛选条件已在其他窗口更新，请重新加载后再应用"
        | "源磁带已更新，请等待界面刷新后重试"
        | "所选素材已改变，请等待界面刷新后重试"
        | crate::model::STALE_MAP_SEARCH
        | "视频地图已更新，请重新拖动"
        | "请先选择要拖动的视频"
        | "缺少所选素材状态，请刷新界面"
        | "所选素材状态无效" => error.to_owned(),
        _ => HOST_DETAILS.to_owned(),
    }
}

fn hide_details(value: &mut Value) {
    if !value.is_null() && value.as_str() != Some("") {
        *value = Value::String(HOST_DETAILS.into());
    }
}

pub(super) fn redact_payload(value: &mut Value) {
    if let Some(error) = value.get_mut("error") {
        hide_details(error);
    }
    let Some(state) = value.get_mut("state").and_then(Value::as_object_mut) else {
        return;
    };
    if let Some(root) = state.get_mut("projectRoot")
        && let Some(path) = root.as_str()
    {
        // Keep the existing nonempty project/title contract without sending its
        // ancestors. Handle both separators, including a Windows host snapshot.
        let name = path
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next();
        *root = Value::String(
            name.filter(|name| !name.is_empty())
                .unwrap_or("Shared project")
                .into(),
        );
    }
    for name in ["message", "tagError", "configError", "proxyStatus"] {
        if let Some(value) = state.get_mut(name) {
            hide_details(value);
        }
    }
    for name in ["organizePlan", "organizationReport"] {
        state.insert(name.into(), Value::Null);
    }
    state.insert("proxyLocationNeeded".into(), Value::Bool(false));
    state.remove("onboardingComplete");
    if let Some(tools) = state.get_mut("mediaTools").and_then(Value::as_object_mut) {
        tools.retain(|key, _| matches!(key.as_str(), "checking" | "error" | "platform"));
    }
    for name in ["appearance", "mediaTools", "preview"] {
        if let Some(error) = state.get_mut(name).and_then(|value| value.get_mut("error")) {
            hide_details(error);
        }
    }
    if let Some(items) = state.get_mut("items").and_then(Value::as_array_mut) {
        for item in items {
            if let Some(error) = item.get_mut("error") {
                hide_details(error);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn guest_payload_keeps_relative_media_and_error_presence_without_host_details() {
        for root in [
            "/Users/private-owner/Projects/Footage",
            "C:\\Users\\private-owner\\Footage",
        ] {
            let owner = json!({"stateRevision":42,"error":format!("Read failed: {root}/private.log"), "state":{
                "projectRoot":root, "projectGeneration":9, "selected":0,
                "message":format!("Saved {root}/database.sqlite3"),
                "tagError":format!("Database error at {root}"), "configError":null,
                "proxyStatus":format!("Encoder failed at {root}"), "proxyLocationNeeded":true,
                "organizePlan":[{"source":format!("{root}/original.mp4"),"destination":"/outside/private.mp4"}],
                "organizationReport":"Failure at /outside/private.mp4",
                "appearance":{"mode":"auto","error":format!("{root}/appearance.json")},
                "onboardingComplete":false,
                "mediaTools":{"checking":false,"error":"C:\\private-tools\\ffmpeg.exe failed","packageManager":"brew","installCommand":"brew install ffmpeg","installStatus":"support","installLog":"private host diagnostics"},
                "preview":{"seconds":2,"error":format!("{root}/original.mp4 failed")},
                "items":[{"index":0,"path":"category/original.mp4","name":"original.mp4","displayLabel":"Literal label","error":format!("{root}/original.mp4 failed")}],
                "rules":[{"name":"Literal tag"}],"filters":{"query":"literal search"}
            }});
            let mut guest = owner.clone();
            redact_payload(&mut guest);
            assert_eq!(guest["stateRevision"], 42);
            assert_eq!(owner["state"]["projectRoot"], root);
            assert_eq!(guest["state"]["projectRoot"], "Footage");
            assert!(guest["state"].get("onboardingComplete").is_none());
            assert_eq!(
                guest["state"]["mediaTools"],
                json!({"checking":false, "error":HOST_DETAILS})
            );
            assert!(!guest.to_string().contains("private"));
            assert_eq!(guest["state"]["tagError"], HOST_DETAILS);
            assert!(guest["state"]["configError"].is_null());
            assert!(guest["state"]["organizePlan"].is_null());
            assert_eq!(guest["state"]["items"][0]["path"], "category/original.mp4");
            assert_eq!(guest["state"]["items"][0]["displayLabel"], "Literal label");
            assert_eq!(guest["state"]["rules"], owner["state"]["rules"]);
            assert_eq!(guest["state"]["filters"], owner["state"]["filters"]);
            assert_eq!(guest["state"]["preview"]["seconds"], 2);
        }
    }

    #[test]
    fn stale_project_generation_error_is_safe_only_as_an_exact_message() {
        let error = "项目或素材列表已更新，请等待界面刷新后重试";
        assert_eq!(command_error(error), error);
        for diagnostic in [
            format!("{error}：/Users/private/project.sqlite3"),
            format!("/Users/private/project.sqlite3：{error}"),
        ] {
            assert_eq!(command_error(&diagnostic), HOST_DETAILS);
        }
    }

    #[test]
    fn stale_filter_tape_and_map_guards_are_visible_only_as_exact_messages() {
        for error in [
            "筛选条件已在其他窗口更新，请重新加载后再应用",
            "源磁带已更新，请等待界面刷新后重试",
            "视频地图已更新，请重新拖动",
            "请先选择要拖动的视频",
        ] {
            assert_eq!(command_error(error), error);
            for diagnostic in [
                format!("{error}：/Users/private/project.sqlite3"),
                format!("C:\\Users\\private\\project.sqlite3：{error}"),
            ] {
                assert_eq!(command_error(&diagnostic), HOST_DETAILS);
            }
        }
    }

    #[test]
    fn guest_command_errors_allow_only_fixed_path_free_guards() {
        assert_eq!(
            command_error("所选素材已改变，请等待界面刷新后重试"),
            "所选素材已改变，请等待界面刷新后重试"
        );
        assert_eq!(
            command_error("无法保存：/Users/private/project.sqlite3"),
            HOST_DETAILS
        );
        let mut payload = json!({"state":null,"error":null,"session":{"role":"guest"}});
        let original = payload.clone();
        redact_payload(&mut payload);
        assert_eq!(payload, original);
    }
}
