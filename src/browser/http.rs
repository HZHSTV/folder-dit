use super::{
    NativeAction,
    assets::ASSETS,
    bridge::{Bridge, ResponseKind},
};
use serde_json::{Value, json};
use std::io::{Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, atomic::Ordering, mpsc};
use std::time::{Duration, Instant};

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; font-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

#[derive(Clone, PartialEq)]
enum Method {
    Get,
    Post,
    Other,
}

struct Request {
    stream: TcpStream,
    method: Method,
    url: String,
    headers: Vec<(String, String)>,
    body: Cursor<Vec<u8>>,
}

impl Request {
    fn method(&self) -> &Method {
        &self.method
    }
    fn url(&self) -> &str {
        &self.url
    }
    fn as_reader(&mut self) -> &mut Cursor<Vec<u8>> {
        &mut self.body
    }
}

pub(super) fn serve(
    server: TcpListener,
    bridge: Arc<Bridge>,
    actions: mpsc::SyncSender<NativeAction>,
) {
    serve_with_access(server, bridge, actions, None);
}

pub(super) fn serve_guest(
    server: TcpListener,
    bridge: Arc<Bridge>,
    actions: mpsc::SyncSender<NativeAction>,
    guest: super::sharing::GuestAccess,
) {
    serve_with_access(server, bridge, actions, Some(guest));
}

fn serve_with_access(
    server: TcpListener,
    bridge: Arc<Bridge>,
    actions: mpsc::SyncSender<NativeAction>,
    guest: Option<super::sharing::GuestAccess>,
) {
    while !bridge.stopping.load(Ordering::Relaxed)
        && guest
            .as_ref()
            .is_none_or(|guest| guest.active.load(Ordering::Acquire))
    {
        let (stream, peer) = match server.accept() {
            Ok(connection) => connection,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            Err(_) => break,
        };
        if guest.is_some() && !super::sharing::permitted_peer(peer.ip()) {
            let _ = stream.shutdown(std::net::Shutdown::Both);
            continue;
        }
        // Reserve at least four request slots for the loopback owner, even if
        // unauthenticated LAN peers send slow/incomplete requests.
        if guest.is_some() && bridge.guest_requests.fetch_add(1, Ordering::Relaxed) >= 4 {
            bridge.guest_requests.fetch_sub(1, Ordering::Relaxed);
            let _ = stream.shutdown(std::net::Shutdown::Both);
            continue;
        }
        // Claim the slot before parsing headers or reading a body. Both accepted
        // sockets and their workers are bounded, including unauthenticated peers.
        if bridge.requests.fetch_add(1, Ordering::Relaxed) >= 8 {
            bridge.requests.fetch_sub(1, Ordering::Relaxed);
            if guest.is_some() {
                bridge.guest_requests.fetch_sub(1, Ordering::Relaxed);
            }
            let _ = stream.shutdown(std::net::Shutdown::Both);
            continue;
        }
        let bridge = Arc::clone(&bridge);
        let actions = actions.clone();
        let guest = guest.clone();
        std::thread::spawn(move || {
            if let Ok(request) = read_request(stream) {
                handle(request, &bridge, &actions, guest.as_ref());
            }
            bridge.requests.fetch_sub(1, Ordering::Relaxed);
            if guest.is_some() {
                bridge.guest_requests.fetch_sub(1, Ordering::Relaxed);
            }
        });
    }
}

fn read_request(mut stream: TcpStream) -> Result<Request, String> {
    // macOS can inherit the listener's O_NONBLOCK flag on accepted sockets.
    // Per-connection deadlines require blocking reads/writes; otherwise large
    // JS/image responses can stop at the first WouldBlock and get truncated.
    stream
        .set_nonblocking(false)
        .map_err(|error| error.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut bytes = Vec::new();
    let mut parsed = None;
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or("Request timeout")?;
        stream
            .set_read_timeout(Some(remaining))
            .map_err(|error| error.to_string())?;
        let mut buffer = [0u8; 4096];
        let length = stream
            .read(&mut buffer)
            .map_err(|error| error.to_string())?;
        if length == 0 {
            return Err("Incomplete request".into());
        }
        bytes.extend_from_slice(&buffer[..length]);
        if parsed.is_none() {
            if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                let end = end + 4;
                if end > 8192 {
                    return Err("Headers too large".into());
                }
                let mut headers = [httparse::EMPTY_HEADER; 32];
                let mut request = httparse::Request::new(&mut headers);
                if !request
                    .parse(&bytes[..end])
                    .map_err(|error| error.to_string())?
                    .is_complete()
                {
                    return Err("Invalid HTTP request".into());
                }
                let method = match request.method {
                    Some("GET") => Method::Get,
                    Some("POST") => Method::Post,
                    _ => Method::Other,
                };
                let url = request.path.ok_or("Missing request path")?.to_string();
                let mut owned_headers: Vec<(String, String)> = Vec::new();
                for header in request.headers {
                    if owned_headers
                        .iter()
                        .any(|(name, _)| name.eq_ignore_ascii_case(header.name))
                    {
                        return Err("Duplicate header".into());
                    }
                    let value = std::str::from_utf8(header.value)
                        .map_err(|error| error.to_string())?
                        .to_string();
                    owned_headers.push((header.name.to_string(), value));
                }
                if owned_headers
                    .iter()
                    .any(|(name, _)| name.eq_ignore_ascii_case("Transfer-Encoding"))
                {
                    return Err("Chunked requests are unsupported".into());
                }
                let body_length = owned_headers
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case("Content-Length"))
                    .map(|(_, value)| value.parse::<usize>())
                    .transpose()
                    .map_err(|error| error.to_string())?
                    .unwrap_or(0);
                if body_length > 60 * 1024 {
                    return Err("Body too large".into());
                }
                parsed = Some((method, url, owned_headers, end, body_length));
            } else if bytes.len() > 8192 {
                return Err("Headers too large".into());
            }
        }
        if let Some((_, _, _, end, body_length)) = &parsed
            && bytes.len() >= end + body_length
        {
            break;
        }
    }
    let (method, url, headers, end, body_length) = parsed.unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|error| error.to_string())?;
    Ok(Request {
        stream,
        method,
        url,
        headers,
        body: Cursor::new(bytes[end..end + body_length].to_vec()),
    })
}

fn header<'a>(request: &'a Request, name: &'static str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|(field, _)| field.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn trusted_request(
    host: Option<&str>,
    origin: Option<&str>,
    site: Option<&str>,
    expected: &str,
) -> bool {
    host == expected.strip_prefix("http://")
        && origin.is_none_or(|origin| origin == expected)
        && site.is_none_or(|site| site == "same-origin" || site == "none")
}

fn handle(
    mut request: Request,
    bridge: &Arc<Bridge>,
    actions: &mpsc::SyncSender<NativeAction>,
    guest: Option<&super::sharing::GuestAccess>,
) {
    if guest.is_some_and(|guest| !guest.active.load(Ordering::Acquire)) {
        respond_json(
            request,
            403,
            json!({"error":"共享已停止，请向主机获取新的邀请链接"}),
        );
        return;
    }
    let origin = guest.map_or(bridge.origin.as_str(), |guest| guest.origin.as_str());
    let token = guest.map_or(bridge.token.as_str(), |guest| guest.token.as_str());
    let url = request.url().to_owned();
    let path = url.split('?').next().unwrap_or(&url);
    // An external link/default-browser launch is a cross-site top-level
    // navigation. Public static assets are safe to serve; only APIs can expose
    // project data or change state and require the origin + token checks.
    let api = path.starts_with("/api/");
    if !trusted_request(
        header(&request, "Host"),
        if api {
            header(&request, "Origin")
        } else {
            None
        },
        if api {
            header(&request, "Sec-Fetch-Site")
        } else {
            None
        },
        origin,
    ) {
        respond(request, 403, "text/plain", b"Forbidden origin".to_vec());
        return;
    }
    if !path.starts_with("/api/") {
        if request.method() != &Method::Get {
            respond(request, 405, "text/plain", b"Method not allowed".to_vec());
            return;
        }
        let path = if path == "/" { "/index.html" } else { path };
        if let Some((_, bytes, mime)) = ASSETS.iter().find(|(name, _, _)| *name == path) {
            respond(request, 200, mime, bytes.to_vec());
        } else {
            respond(request, 404, "text/plain", b"Not found".to_vec());
        }
        return;
    }
    // pagehide uses sendBeacon, which cannot attach an Authorization header.
    // Only this endpoint accepts the same token in a bounded, same-origin body.
    if path == "/api/disconnect" && request.method() == &Method::Post {
        let valid = body(&mut request)
            .ok()
            .is_some_and(|value| value["token"] == token);
        if valid && guest.is_none() {
            *bridge.disconnect_at.lock().unwrap() = Some(Instant::now() + Duration::from_secs(8));
        }
        respond_json(request, if valid { 200 } else { 401 }, json!({"ok":valid}));
        return;
    }
    let authorization = format!("Bearer {token}");
    if header(&request, "Authorization") != Some(authorization.as_str()) {
        respond_json(
            request,
            401,
            json!({"error":"本地会话无效，请使用应用启动时打开的地址"}),
        );
        return;
    }
    if guest.is_none() && header(&request, "X-Folder-Companion") != Some("map") {
        bridge.touch();
    }
    // Pair snapshots and the collaboration revision atomically. A client must
    // never see an old snapshot carrying a newer command revision.
    let _serial = bridge.command_gate.lock().unwrap();
    if guest.is_some_and(|guest| !guest.active.load(Ordering::Acquire)) {
        respond_json(request, 403, json!({"error":"共享已停止"}));
        return;
    }
    match (request.method().clone(), path) {
        (Method::Get, "/api/state") => {
            let value = snapshot_response(bridge, guest.is_some());
            drop(_serial);
            respond_guest_json(request, value, guest);
        }
        (Method::Get, "/api/session") => {
            let value = session_response(bridge, guest.is_some());
            drop(_serial);
            respond_guest_json(request, value, guest);
        }
        (Method::Post, "/api/sharing") if guest.is_none() => {
            let result = body(&mut request).and_then(|value| {
                let enabled = value["enabled"].as_bool().ok_or("缺少共享开关")?;
                if enabled {
                    if bridge.dialog_open.load(Ordering::Acquire) {
                        return Err("请先完成本地文件选择".into());
                    }
                    let address = value["address"].as_str().ok_or("请选择本机局域网地址")?;
                    bridge.start_sharing(address, actions.clone())?;
                } else {
                    bridge.sharing.lock().unwrap().take();
                }
                bridge.command_revision.fetch_add(1, Ordering::AcqRel);
                Ok(())
            });
            let session = session_response(bridge, false);
            drop(_serial);
            match result {
                Ok(()) => respond_json(request, 200, session),
                Err(error) => respond_result(request, Err(error)),
            }
        }
        (Method::Get, "/api/poll") => {
            let after = url
                .split_once("?after=")
                .and_then(|(_, value)| value.parse::<u64>().ok())
                .unwrap_or(0);
            let batch = bridge.response(ResponseKind::Poll(after), guest.is_some());
            drop(_serial);
            respond_guest_json(request, batch, guest);
        }
        (Method::Post, "/api/map/search") => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct MapSearch {
                filters: Value,
                project_generation: u64,
                map_revision: String,
            }
            let result = body(&mut request).and_then(|body| {
                let query: MapSearch = serde_json::from_value(body).map_err(|_| "搜索条件无效")?;
                bridge.search_video_map(
                    query.filters,
                    query.project_generation,
                    &query.map_revision,
                )
            });
            drop(_serial);
            match result {
                Ok(indices) => respond_guest_json(request, json!({"indices":indices}), guest),
                Err(error) => respond_result(
                    request,
                    Err(if guest.is_some() {
                        super::guest::command_error(&error)
                    } else {
                        error
                    }),
                ),
            }
        }
        (Method::Post, "/api/command") => {
            let result =
                body(&mut request).and_then(|value| execute_command(bridge, &value, guest));
            let mut value = snapshot_response(bridge, guest.is_some());
            value["ok"] = json!(true);
            drop(_serial);
            match result {
                Ok(()) => respond_guest_json(request, value, guest),
                Err(error) => respond_result(
                    request,
                    Err(if guest.is_some() {
                        super::guest::command_error(&error)
                    } else {
                        error
                    }),
                ),
            }
        }
        (Method::Post, "/api/action") if guest.is_none() => {
            let value = match body(&mut request) {
                Ok(value) => value,
                Err(error) => {
                    respond_result(request, Err(error));
                    return;
                }
            };
            let Some(name) = value["name"].as_str() else {
                respond_result(request, Err("缺少本地操作".into()));
                return;
            };
            if name == "shutdown" {
                respond_result(request, Ok(()));
                bridge.stopping.store(true, Ordering::Relaxed);
                return;
            }
            if !matches!(
                name,
                "chooseProject"
                    | "chooseProxyLocation"
                    | "importDatabase"
                    | "exportDatabase"
                    | "importPreset"
                    | "exportPreset"
                    | "exportRange"
                    | "chooseMediaTools"
            ) {
                respond_result(request, Err("未知的本地操作".into()));
                return;
            }
            let language = match native_language(value.get("locale")) {
                Ok(language) => language,
                Err(error) => {
                    respond_result(request, Err(error));
                    return;
                }
            };
            let generation = if matches!(name, "chooseProject" | "chooseMediaTools") {
                None
            } else {
                let Some(generation) = value["projectGeneration"].as_u64() else {
                    respond_result(request, Err("缺少项目状态，请刷新界面".into()));
                    return;
                };
                if bridge
                    .state()
                    .is_none_or(|state| state["projectGeneration"] != generation)
                {
                    respond_result(request, Err("项目已改变，请重试此操作".into()));
                    return;
                }
                Some(generation)
            };
            if bridge.sharing.lock().unwrap().is_some()
                && value["commandRevision"].as_u64()
                    != Some(bridge.command_revision.load(Ordering::Acquire))
            {
                respond_result(
                    request,
                    Err("协作工作区已更新，请等待界面刷新后重试".into()),
                );
                return;
            }
            let selection = if name == "exportRange" {
                let Some(expected) = value.get("expectedSelection") else {
                    respond_result(request, Err("缺少所选素材状态，请刷新界面".into()));
                    return;
                };
                if bridge
                    .state()
                    .is_none_or(|state| state["selected"] != *expected)
                {
                    respond_result(request, Err("所选素材已改变，请重新设置导出范围".into()));
                    return;
                }
                Some(json!({"index":expected}))
            } else {
                None
            };
            if bridge.dialog_open.swap(true, Ordering::Relaxed) {
                respond_result(request, Err("已有文件选择窗口打开".into()));
                return;
            }
            let (reply, response) = mpsc::sync_channel(1);
            let sent = actions.try_send(NativeAction {
                name: name.into(),
                language,
                use_project: value["useProject"] == true,
                generation,
                selection,
                reply,
            });
            // Native dialogs may remain open indefinitely. Their explicit guard
            // blocks commands while polls and Stop sharing stay responsive.
            drop(_serial);
            let result = match sent {
                Ok(()) => response.recv().unwrap_or_else(|_| Err("应用已关闭".into())),
                Err(_) => Err("无法打开本地文件选择窗口".into()),
            };
            let serial = bridge.command_gate.lock().unwrap();
            // Only an acknowledged native IPC command advances the revision;
            // a canceled picker has no shared update to publish.
            bridge.dialog_open.store(false, Ordering::Relaxed);
            let mut value = snapshot_response(bridge, false);
            value["ok"] = json!(true);
            drop(serial);
            match result {
                Ok(applied) => {
                    value["applied"] = json!(applied);
                    respond_json(request, 200, value);
                }
                Err(error) => respond_result(request, Err(error)),
            }
        }
        _ => respond_json(request, 404, json!({"error":"Unknown endpoint"})),
    }
}

// Callers hold command_gate; Bridge additionally freezes autonomous IPC state
// and invitation transitions while capturing the whole response.
fn snapshot_response(bridge: &Bridge, guest: bool) -> Value {
    bridge.response(ResponseKind::Snapshot, guest)
}

fn session_response(bridge: &Bridge, guest: bool) -> Value {
    bridge.response(ResponseKind::Session, guest)
}

// Recheck after snapshot construction: the IPC reader can revoke a sharing
// session during an owner project switch independently of the HTTP command gate.
fn respond_guest_json(
    request: Request,
    mut value: Value,
    guest: Option<&super::sharing::GuestAccess>,
) {
    if guest.is_some() {
        super::guest::redact_payload(&mut value);
    }
    if guest.is_some_and(|guest| !guest.active.load(Ordering::Acquire)) {
        respond_json(request, 403, json!({"error":"共享已停止"}));
    } else {
        respond_json(request, 200, value);
    }
}

// Caller holds command_gate so guards and dispatch are atomic for both views.
pub(super) fn execute_command(
    bridge: &Bridge,
    value: &Value,
    guest: Option<&super::sharing::GuestAccess>,
) -> Result<(), String> {
    let command = &value["command"];
    let kind = command["type"].as_str().ok_or("缺少操作类型")?;
    if guest.is_some_and(|guest| !guest.active.load(Ordering::Acquire)) {
        return Err("共享已停止".into());
    }
    if guest.is_some() && !guest_command_allowed(kind) {
        return Err("此操作只能由主机执行".into());
    }
    if !renderer_command_allowed(kind) {
        return Err("此操作只能通过本地文件对话框执行".into());
    }
    if bridge.dialog_open.load(Ordering::Relaxed) && !matches!(kind, "preview_width" | "thumbnails")
    {
        return Err("请先完成本地文件选择".into());
    }
    let host_preference = matches!(
        kind,
        "toggle_preview_mute" | "preview_volume" | "finish_onboarding"
    );
    let project_scoped = !host_preference
        && !matches!(
            kind,
            "preview_width" | "dialog" | "appearance" | "language" | "fullscreen_default"
        );
    if let Some(state) = bridge.state()
        && project_scoped
        && value["projectGeneration"] != state["projectGeneration"]
    {
        return Err("素材列表已更新，请重试此操作".into());
    }
    let shared = guest.is_some() || bridge.sharing.lock().unwrap().is_some();
    // Host audio and guide dismissal do not depend on the latest media edit.
    let changes_shared_state =
        !host_preference && !matches!(kind, "thumbnails" | "preview_width" | "dialog");
    if shared
        && changes_shared_state
        && value["commandRevision"].as_u64()
            != Some(bridge.command_revision.load(Ordering::Acquire))
    {
        return Err("其他协作者已更新工作区，请等待界面刷新后重试".into());
    }
    // Guests may only edit the shared selection. Pass the same index into the
    // serial IPC selection guard so a selection change before execution rejects the drop.
    let guest_map_edit = guest.is_some() && kind == "map_reclassify";
    if guest_map_edit && command["index"] != value["expectedSelection"] {
        return Err("请先选择要拖动的视频".into());
    }
    let selection = if selection_command(kind) || guest_map_edit {
        let expected = value
            .get("expectedSelection")
            .ok_or("缺少所选素材状态，请刷新界面")?;
        if !(expected.is_null() || expected.as_u64().is_some()) {
            return Err("所选素材状态无效".into());
        }
        Some(json!({"index":expected}))
    } else {
        None
    };
    let scope = if project_scoped {
        value["projectGeneration"].as_u64()
    } else {
        None
    };
    bridge.command_guarded(command.clone(), scope, selection)
}

fn renderer_command_allowed(kind: &str) -> bool {
    matches!(
        kind,
        "refresh"
            | "prepare_organization"
            | "execute_organization"
            | "cancel_organization"
            | "close_organization"
            | "copy_verification"
            | "appearance"
            | "language"
            | "fullscreen_default"
            | "toggle_preview_mute"
            | "preview_volume"
            | "merge_duplicate_rules"
            | "select"
            | "navigate"
            | "filters"
            | "playback_speed"
            | "playback_mode"
            | "autoplay"
            | "file_view"
            | "idle_render"
            | "idle_delay"
            | "hardware_decode"
            | "video_acceleration"
            | "check_media_tools"
            | "install_media_tools"
            | "finish_onboarding"
            | "preview_width"
            | "pause_preview"
            | "toggle_playback"
            | "seek"
            | "source_tape_seek"
            | "step"
            | "mark"
            | "clear_mark"
            | "clear_range"
            | "cancel_export"
            | "generate_label"
            | "generate_all_labels"
            | "clear_label"
            | "trash"
            | "apply_tag"
            | "apply_tags"
            | "map_reclassify"
            | "clear_tag"
            | "manual_date"
            | "save_rule"
            | "save_dimension"
            | "delete_rule"
            | "shortcut"
            | "thumbnails"
            | "dialog"
            | "open_proxy_dialog"
            | "close_proxy_dialog"
    )
}

fn native_language(value: Option<&Value>) -> Result<folder::appearance::Language, String> {
    use folder::appearance::Language;
    match value {
        // Legacy clients have no resolved browser locale to send.
        None => Ok(Language::SimplifiedChinese),
        Some(value) if value == "zh-CN" => Ok(Language::SimplifiedChinese),
        Some(value) if value == "en" => Ok(Language::English),
        _ => Err("原生对话框语言无效".into()),
    }
}

fn guest_command_allowed(kind: &str) -> bool {
    matches!(
        kind,
        "select"
            | "navigate"
            | "filters"
            | "pause_preview"
            | "toggle_playback"
            | "seek"
            | "source_tape_seek"
            | "step"
            | "mark"
            | "clear_mark"
            | "clear_range"
            | "generate_label"
            | "clear_label"
            | "apply_tag"
            | "apply_tags"
            | "map_reclassify"
            | "clear_tag"
            | "manual_date"
            | "thumbnails"
    )
}

fn selection_command(kind: &str) -> bool {
    // Source Tape seeks use absolute tape coordinates and an IPC-validated tape
    // revision. Natural clip transitions must not invalidate an otherwise valid
    // tape seek merely because the selected source has advanced.
    matches!(
        kind,
        "navigate"
            | "pause_preview"
            | "toggle_playback"
            | "seek"
            | "step"
            | "mark"
            | "clear_mark"
            | "clear_range"
            | "generate_label"
            | "clear_label"
            | "apply_tag"
            | "apply_tags"
            | "clear_tag"
            | "manual_date"
            | "trash"
            | "shortcut"
    )
}

fn body(request: &mut Request) -> Result<Value, String> {
    let mut bytes = Vec::new();
    request
        .as_reader()
        .take(60 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > 60 * 1024 {
        return Err("请求过大".into());
    }
    serde_json::from_slice(&bytes).map_err(|error| format!("无效请求：{error}"))
}

fn respond_result(request: Request, result: Result<(), String>) {
    match result {
        Ok(()) => respond_json(request, 200, json!({"ok":true})),
        Err(error) => respond_json(request, 400, json!({"ok":false,"error":error})),
    }
}

fn respond_json(request: Request, status: u16, value: Value) {
    respond(
        request,
        status,
        "application/json; charset=utf-8",
        serde_json::to_vec(&value).unwrap(),
    );
}

fn respond(mut request: Request, status: u16, mime: &str, bytes: Vec<u8>) {
    let headers = format!(
        "HTTP/1.1 {status} Response\r\nContent-Length: {}\r\nContent-Type: {mime}\r\nConnection: close\r\nCache-Control: no-store\r\nContent-Security-Policy: {CSP}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\n\r\n",
        bytes.len()
    );
    let _ = request
        .stream
        .write_all(headers.as_bytes())
        .and_then(|_| request.stream.write_all(&bytes));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_dialog_language_accepts_only_resolved_supported_locales() {
        use folder::appearance::Language;
        assert_eq!(native_language(None).unwrap(), Language::SimplifiedChinese);
        assert_eq!(
            native_language(Some(&json!("en"))).unwrap(),
            Language::English
        );
        assert_eq!(
            native_language(Some(&json!("zh-CN"))).unwrap(),
            Language::SimplifiedChinese
        );
        for value in [
            json!("auto"),
            json!("fr"),
            json!("en-US"),
            json!(null),
            json!(2),
        ] {
            assert!(native_language(Some(&value)).is_err());
        }
    }
    #[test]
    fn rejects_remote_origins_and_dns_rebinding() {
        let origin = "http://127.0.0.1:1234";
        assert!(trusted_request(
            Some("127.0.0.1:1234"),
            Some(origin),
            Some("same-origin"),
            origin
        ));
        assert!(trusted_request(
            Some("127.0.0.1:1234"),
            None,
            Some("none"),
            origin
        ));
        assert!(!trusted_request(Some("evil.test:1234"), None, None, origin));
        assert!(!trusted_request(
            Some("127.0.0.1:1234"),
            Some("https://evil.test"),
            None,
            origin
        ));
        assert!(!trusted_request(
            Some("127.0.0.1:1234"),
            None,
            Some("cross-site"),
            origin
        ));
    }
    #[test]
    fn source_tape_seeking_is_shared_but_playback_mode_is_host_only() {
        assert!(renderer_command_allowed("playback_mode"));
        assert!(!guest_command_allowed("playback_mode"));
        assert!(renderer_command_allowed("source_tape_seek"));
        assert!(guest_command_allowed("source_tape_seek"));
        // A tape seek owns its atomic revision guard in the IPC adapter; unlike
        // a clip seek, it is independent of the currently selected clip.
        assert!(!selection_command("source_tape_seek"));
        assert!(selection_command("seek"));
    }

    #[test]
    fn guest_commands_exclude_file_mutations_settings_and_generic_shortcuts() {
        assert!(renderer_command_allowed("idle_delay"));
        for kind in [
            "toggle_preview_mute",
            "preview_volume",
            "finish_onboarding",
            "install_media_tools",
            "check_media_tools",
        ] {
            assert!(renderer_command_allowed(kind));
            assert!(!guest_command_allowed(kind));
            assert!(!selection_command(kind));
        }
        for command in [
            "fullscreen_default",
            "merge_duplicate_rules",
            "import_preset",
            "export_preset",
            "trash",
            "shortcut",
            "save_rule",
            "delete_rule",
            "generate_all_labels",
            "execute_organization",
            "appearance",
            "language",
            "playback_speed",
            "idle_delay",
            "autoplay",
            "preview_width",
            "dialog",
            "open_project",
            "shutdown",
        ] {
            assert!(!guest_command_allowed(command), "allowed {command}");
        }
        for command in [
            "select",
            "seek",
            "mark",
            "apply_tag",
            "apply_tags",
            "manual_date",
            "generate_label",
            "clear_label",
            "thumbnails",
        ] {
            assert!(guest_command_allowed(command), "rejected {command}");
        }
    }

    #[test]
    fn browser_commands_cannot_supply_filesystem_destinations() {
        for command in [
            "import_preset",
            "export_preset",
            "open_project",
            "proxy_location",
            "import_database",
            "export_database",
            "export_range",
            "shutdown",
            "shell",
        ] {
            assert!(!renderer_command_allowed(command));
        }
        for command in ["select", "seek", "mark", "save_rule", "trash"] {
            assert!(renderer_command_allowed(command));
        }
    }
}
