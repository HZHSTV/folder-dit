use super::{NativeAction, assets::ASSETS, bridge::Bridge};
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
    while !bridge.stopping.load(Ordering::Relaxed) {
        let (stream, _) = match server.accept() {
            Ok(connection) => connection,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            Err(_) => break,
        };
        // Claim the slot before parsing headers or reading a body. Both accepted
        // sockets and their workers are bounded, including unauthenticated peers.
        if bridge.requests.fetch_add(1, Ordering::Relaxed) >= 8 {
            bridge.requests.fetch_sub(1, Ordering::Relaxed);
            let _ = stream.shutdown(std::net::Shutdown::Both);
            continue;
        }
        let bridge = Arc::clone(&bridge);
        let actions = actions.clone();
        std::thread::spawn(move || {
            if let Ok(request) = read_request(stream) {
                handle(request, &bridge, &actions);
            }
            bridge.requests.fetch_sub(1, Ordering::Relaxed);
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

fn handle(mut request: Request, bridge: &Bridge, actions: &mpsc::SyncSender<NativeAction>) {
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
        &bridge.origin,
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
            .is_some_and(|value| value["token"] == bridge.token);
        if valid {
            *bridge.disconnect_at.lock().unwrap() = Some(Instant::now() + Duration::from_secs(8));
        }
        respond_json(request, if valid { 200 } else { 401 }, json!({"ok":valid}));
        return;
    }
    let authorization = format!("Bearer {}", bridge.token);
    if header(&request, "Authorization") != Some(authorization.as_str()) {
        respond_json(
            request,
            401,
            json!({"error":"本地会话无效，请使用应用启动时打开的地址"}),
        );
        return;
    }
    bridge.touch();
    match (request.method().clone(), path) {
        (Method::Get, "/api/state") => respond_json(request, 200, json!({"state":bridge.state()})),
        (Method::Get, "/api/poll") => {
            let after = url
                .split_once("?after=")
                .and_then(|(_, value)| value.parse::<u64>().ok())
                .unwrap_or(0);
            respond_json(request, 200, bridge.poll(after));
        }
        (Method::Post, "/api/command") => {
            let result = body(&mut request).and_then(|value| {
                let command = &value["command"];
                let kind = command["type"].as_str().ok_or("缺少操作类型")?;
                if !renderer_command_allowed(kind) {
                    return Err("此操作只能通过本地文件对话框执行".into());
                }
                if bridge.dialog_open.load(Ordering::Relaxed)
                    && !matches!(kind, "preview_width" | "thumbnails")
                {
                    return Err("请先完成本地文件选择".into());
                }
                if let Some(state) = bridge.state()
                    && kind != "preview_width"
                    && kind != "dialog"
                    && kind != "appearance"
                    && kind != "language"
                    && value["projectGeneration"] != state["projectGeneration"]
                {
                    return Err("素材列表已更新，请重试此操作".into());
                }
                let scope =
                    if matches!(kind, "preview_width" | "dialog" | "appearance" | "language") {
                        None
                    } else {
                        value["projectGeneration"].as_u64()
                    };
                bridge.command_scoped(command.clone(), scope)
            });
            respond_result(request, result);
        }
        (Method::Post, "/api/action") => {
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
            if bridge.dialog_open.swap(true, Ordering::Relaxed) {
                respond_result(request, Err("已有文件选择窗口打开".into()));
                return;
            }
            let (reply, response) = mpsc::sync_channel(1);
            let result = match actions.try_send(NativeAction {
                name: name.into(),
                use_project: value["useProject"] == true,
                generation,
                language,
                reply,
            }) {
                Ok(()) => response.recv().unwrap_or_else(|_| Err("应用已关闭".into())),
                Err(_) => Err("无法打开本地文件选择窗口".into()),
            };
            bridge.dialog_open.store(false, Ordering::Relaxed);
            respond_result(request, result);
        }
        _ => respond_json(request, 404, json!({"error":"Unknown endpoint"})),
    }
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
            | "select"
            | "navigate"
            | "filters"
            | "autoplay"
            | "file_view"
            | "idle_render"
            | "hardware_decode"
            | "video_acceleration"
            | "check_media_tools"
            | "preview_width"
            | "toggle_playback"
            | "seek"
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
            | "clear_tag"
            | "manual_date"
            | "save_rule"
            | "delete_rule"
            | "shortcut"
            | "thumbnails"
            | "dialog"
            | "open_proxy_dialog"
            | "close_proxy_dialog"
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
    fn browser_commands_cannot_supply_filesystem_destinations() {
        for command in [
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

#[cfg(test)]
mod locale_tests {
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
}
