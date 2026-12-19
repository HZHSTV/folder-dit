#!/usr/bin/env python3
"""Exercise the compiled local browser host without opening a media project.

Uses only Python's standard library. The child runs from a temporary directory
with separate recent-project and appearance settings, so asset checks verify that the
executable does not depend on its source checkout at runtime.
"""

from __future__ import annotations

import argparse
from collections import deque
from html.parser import HTMLParser
import http.client
import json
import os
from pathlib import Path
import queue
import re
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import parse_qs, urljoin, urlsplit


ROOT = Path(__file__).resolve().parents[1]
MAX_RESPONSE = 8 * 1024 * 1024


def require(condition: bool, message: str) -> None:
    if not condition:
        raise AssertionError(message)


class AssetReferences(HTMLParser):
    def __init__(self) -> None:
        super().__init__()
        self.scripts: list[str] = []
        self.styles: list[str] = []

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        values = dict(attrs)
        if tag == "script" and values.get("src"):
            self.scripts.append(values["src"])
        if tag == "link" and values.get("rel") == "stylesheet" and values.get("href"):
            self.styles.append(values["href"])


class BrowserHost:
    def __init__(self, binary: Path, directory: Path, project: Path | None = None, *, native: bool = False) -> None:
        environment = os.environ.copy()
        environment["FOLDER_PROJECT_REGISTRY"] = str(directory / "recent-projects.tsv")
        environment["FOLDER_APPEARANCE_CONFIG"] = str(directory / "appearance.json")
        environment["FOLDER_MEDIA_TOOLS_CONFIG"] = str(directory / "media-tools.json")
        self.directory = directory
        self.origin = ""
        self.address: tuple[str, int] | None = None
        self.token = ""
        self.log: deque[str] = deque(maxlen=40)
        self.lines: queue.Queue[str] = queue.Queue(maxsize=40)
        self.process = subprocess.Popen(
            [str(binary), *(["desktop"] if native else ["browser", "--no-open"]), *(["--project", str(project)] if project else [])],
            cwd=directory,
            env=environment,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
            start_new_session=os.name != "nt",
        )
        for stream in (self.process.stdout, self.process.stderr):
            threading.Thread(target=self._capture, args=(stream,), daemon=True).start()

    def _capture(self, stream) -> None:
        try:
            while line := stream.readline(8192):
                self.log.append(line.rstrip())
                try:
                    self.lines.put_nowait(line)
                except queue.Full:
                    pass
        finally:
            stream.close()

    def start(self) -> None:
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            try:
                line = self.lines.get(timeout=0.1)
            except queue.Empty:
                require(self.process.poll() is None, "Browser host exited before announcing its URL")
                continue
            if not line.startswith("Folder DIT: "):
                continue
            location = urlsplit(line.removeprefix("Folder DIT: ").strip())
            token = parse_qs(location.fragment).get("token", [""])[0]
            require(location.scheme == "http" and location.hostname == "127.0.0.1", "Host did not bind to IPv4 loopback")
            require(location.port is not None, "Host URL has no port")
            require(re.fullmatch(r"[0-9a-f]{64}", token) is not None, "Host session token is invalid")
            self.origin = f"http://127.0.0.1:{location.port}"
            self.address = ("127.0.0.1", location.port)
            self.token = token
            return
        raise TimeoutError("Browser host did not announce its URL within 20 seconds")

    def request(
        self,
        path: str,
        *,
        method: str = "GET",
        authenticated: bool = True,
        headers: dict[str, str] | None = None,
        value=None,
        timeout: float = 5,
    ) -> tuple[int, dict[str, str], bytes]:
        require(self.address is not None, "Browser host has no listening address")
        request_headers = {"Origin": self.origin, "Sec-Fetch-Site": "same-origin"}
        if authenticated:
            request_headers["Authorization"] = f"Bearer {self.token}"
        if headers:
            request_headers.update(headers)
        body = None
        if value is not None:
            body = json.dumps(value).encode("utf-8")
            request_headers["Content-Type"] = "application/json"
        connection = http.client.HTTPConnection(*self.address, timeout=timeout)
        try:
            connection.request(method, path, body=body, headers=request_headers)
            response = connection.getresponse()
            data = response.read(MAX_RESPONSE + 1)
            require(len(data) <= MAX_RESPONSE, "Host response exceeded the smoke-test size limit")
            declared = response.getheader("Content-Length")
            require(declared is not None and declared.isdecimal(), f"{path}: response has no valid Content-Length")
            require(len(data) == int(declared), f"{path}: response was truncated ({len(data)} of {declared} bytes)")
            return response.status, {name.lower(): value for name, value in response.getheaders()}, data
        finally:
            connection.close()

    def initial_state(self) -> dict:
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            status, _, body = self.request("/api/state")
            require(status == 200, f"Authenticated state request returned {status}")
            state = json.loads(body).get("state")
            if state is not None:
                require(isinstance(state, dict), "Initial state is not an object")
                require(state.get("projectRoot") is None and state.get("items") == [], "Host opened a project without a user action")
                require(isinstance(state.get("projectGeneration"), int), "Initial state has no generation")
                return state
            time.sleep(0.05)
        raise TimeoutError("Rust backend did not provide initial state within 10 seconds")

    def rejects_raw(self, label: str, request: bytes, timeout: float = 3) -> None:
        require(self.address is not None, "Browser host has no listening address")
        started = time.monotonic()
        data = bytearray()
        with socket.create_connection(self.address, timeout=timeout) as client:
            client.settimeout(timeout)
            try:
                client.sendall(request)
                while True:
                    chunk = client.recv(4096)
                    if not chunk:
                        break
                    data.extend(chunk)
                    require(len(data) <= 4096, f"{label}: rejection response was unexpectedly large")
            except (ConnectionResetError, BrokenPipeError):
                pass
            except socket.timeout as error:
                raise AssertionError(f"{label}: connection did not close within {timeout:g} seconds") from error
        require(time.monotonic() - started <= timeout + 0.5, f"{label}: rejection exceeded its deadline")
        if data:
            status = re.match(rb"HTTP/1\.[01] (\d{3}) ", data)
            require(status is not None and int(status[1]) in (400, 408, 413, 431), f"{label}: malformed request was not rejected")

    def shutdown(self) -> None:
        status, _, body = self.request("/api/action", method="POST", value={"name": "shutdown"})
        require(status == 200 and json.loads(body).get("ok") is True, "Shutdown request was rejected")
        try:
            result = self.process.wait(timeout=15)
        except subprocess.TimeoutExpired as error:
            raise AssertionError("Browser host did not exit within 15 seconds after shutdown") from error
        require(result == 0, f"Browser host exited with status {result}")
        deadline = time.monotonic() + 2
        while time.monotonic() < deadline:
            try:
                with socket.create_connection(self.address, timeout=0.2):
                    pass
            except OSError:
                return
            time.sleep(0.05)
        raise AssertionError("Browser host left its listening port open after shutdown")

    def cleanup(self) -> None:
        if self.process.poll() is not None:
            return
        if self.address is not None:
            try:
                self.request("/api/action", method="POST", value={"name": "shutdown"}, timeout=2)
            except (OSError, http.client.HTTPException, AssertionError):
                pass
        try:
            self.process.wait(timeout=15)
            return
        except subprocess.TimeoutExpired:
            pass
        if os.name == "nt":
            # Capture descendants while the host still exists. The host's Job
            # Object also kills its backend when these handles are closed.
            subprocess.run(["taskkill", "/PID", str(self.process.pid), "/T", "/F"], capture_output=True, timeout=10, check=False)
        else:
            # The backend uses a separate process group within this test's
            # private session. Restrict cleanup to that session, even if the
            # host is stuck and cannot perform its normal process-tree cleanup.
            snapshot = subprocess.run(["ps", "-axo", "pid="], capture_output=True, text=True, timeout=5, check=False)
            for value in snapshot.stdout.split():
                try:
                    pid = int(value)
                    if os.getsid(pid) == self.process.pid:
                        os.kill(pid, signal.SIGKILL)
                except (ValueError, ProcessLookupError, PermissionError):
                    pass
        self.process.wait(timeout=5)

    def diagnostics(self) -> str:
        # Never print the bearer token, including when startup parsing failed.
        return "\n".join(re.sub(r"(?<=token=)[0-9a-f]+", "<redacted>", line) for line in list(self.log)[-12:])


def verify_assets(host: BrowserHost) -> None:
    status, headers, body = host.request(
        "/", authenticated=False,
        headers={"Origin": "https://example.invalid", "Sec-Fetch-Site": "cross-site"},
    )
    require(status == 200, f"Default-browser document navigation returned {status}")
    require(headers.get("content-type", "").startswith("text/html"), "Root document is not HTML")
    policy = headers.get("content-security-policy", "")
    for directive in ("default-src 'none'", "script-src 'self'", "connect-src 'self'", "frame-ancestors 'none'"):
        require(directive in policy, f"Root CSP is missing {directive}")
    require("'unsafe-eval'" not in policy, "Root CSP allows eval")
    require(headers.get("x-content-type-options") == "nosniff", "Root document is missing nosniff")
    require(headers.get("referrer-policy") == "no-referrer", "Root document can leak its URL in referrers")
    document = body.decode("utf-8")
    require("Folder DIT" in document and 'id="root"' in document, "Embedded root document is incomplete")
    require(host.token not in document, "Public static document contains the session token")
    assets = AssetReferences()
    assets.feed(document)
    require(bool(assets.scripts), "Embedded document references no compiled JavaScript")
    for asset in assets.scripts + assets.styles:
        location = urlsplit(urljoin(host.origin + "/", asset))
        require(f"{location.scheme}://{location.netloc}" == host.origin, "Frontend loads a remote asset")
        require(location.path.endswith((".js", ".css")), "Frontend references an uncompiled source asset")
        status, _, content = host.request(location.path, authenticated=False)
        require(status == 200 and bool(content), f"Embedded asset is unavailable: {location.path}")
    for name in ("install-ffmpeg.ps1", "install-ffmpeg.sh"):
        status, _, content = host.request("/" + name, authenticated=False)
        require(status == 200 and content == (ROOT / "scripts" / name).read_bytes(), f"Installer script missing or stale: {name}")
    print("PASS embedded HTML/assets, installer scripts, and browser CSP", flush=True)


def verify_boundaries(host: BrowserHost, state: dict) -> None:
    cases = [
        ("missing token", False, {}, 401),
        ("wrong token", True, {"Authorization": "Bearer invalid"}, 401),
        ("foreign Origin", True, {"Origin": "https://example.invalid"}, 403),
        ("foreign Host", True, {"Host": "example.invalid"}, 403),
        ("cross-site API", True, {"Sec-Fetch-Site": "cross-site"}, 403),
    ]
    for label, authenticated, headers, expected in cases:
        status, _, _ = host.request("/api/state", authenticated=authenticated, headers=headers)
        require(status == expected, f"{label}: expected {expected}, got {status}")
    for kind in ("open_project", "proxy_location", "import_database", "export_database", "import_preset", "export_preset", "export_range", "shutdown", "shell"):
        status, _, body = host.request(
            "/api/command", method="POST",
            value={"projectGeneration": state["projectGeneration"], "command": {"type": kind, "path": str(host.directory)}},
        )
        result = json.loads(body)
        require(status == 400 and result.get("ok") is False and "本地文件对话框" in result.get("error", ""), f"Renderer command crossed the native-action boundary: {kind}")
    print("PASS authentication, origin checks, and native-action boundary", flush=True)


def verify_malformed_requests(host: BrowserHost) -> None:
    authority = host.origin.removeprefix("http://").encode("ascii")
    prefix = b"GET / HTTP/1.1\r\nHost: " + authority + b"\r\n"
    cases = [
        ("malformed header", prefix + b"Invalid Header\r\n\r\n"),
        ("oversized headers", prefix + b"X-Padding: " + b"a" * 9000 + b"\r\n\r\n"),
        ("duplicate headers", prefix + b"hOsT: " + authority + b"\r\n\r\n"),
        ("oversized body declaration", prefix + b"Content-Length: 61441\r\n\r\n"),
        ("invalid body length", prefix + b"Content-Length: -1\r\n\r\n"),
        ("chunked body", prefix + b"Transfer-Encoding: chunked\r\n\r\n"),
    ]
    for label, request in cases:
        host.rejects_raw(label, request)
    # Keep the write side open: a byte bound alone must not leave a worker
    # waiting forever for an unauthenticated peer to finish its request body.
    host.rejects_raw(
        "incomplete body deadline",
        b"POST /api/disconnect HTTP/1.1\r\nHost: " + authority + b"\r\nContent-Length: 20\r\n\r\n{",
        timeout=8,
    )
    host.initial_state()
    print("PASS malformed requests, size limits, and incomplete-body deadline", flush=True)


def verify_appearance(host: BrowserHost) -> None:
    path = host.directory / "appearance.json"
    require(not path.exists(), "Startup wrote appearance settings without a user action")
    state = host.initial_state()
    require(state.get("onboardingComplete") is False, "First launch did not request onboarding")
    require(state.get("appearance") == {"mode": "auto", "language": "auto", "fullscreen": False, "error": None}, "Missing preference did not default to Auto")
    status, _, body = host.request(
        "/api/command", method="POST",
        # This personal setting is independent of stale project generations.
        value={"projectGeneration": 9999, "command": {"type": "appearance", "mode": "dark"}},
    )
    require(status == 200 and json.loads(body).get("ok") is True, "Unable to save appearance without an open project")
    require(json.loads(path.read_text()) == {"version": 1, "mode": "dark", "language": "auto", "fullscreen": False}, "Appearance was not persisted")
    status, _, _ = host.request(
        "/api/command", method="POST",
        value={"projectGeneration": 9999, "command": {"type": "language", "language": "en"}},
    )
    require(status == 200, "Unable to save language without an open project")
    require(json.loads(path.read_text()) == {"version": 1, "mode": "dark", "language": "en", "fullscreen": False}, "Language was not persisted with appearance")
    status, _, body = host.request(
        "/api/command", method="POST",
        value={"projectGeneration": 9999, "command": {"type": "fullscreen_default", "enabled": True}},
    )
    require(status == 200 and json.loads(body)["state"]["appearance"]["fullscreen"] is True, "Fullscreen preference was not published")
    require(json.loads(path.read_text()) == {"version": 1, "mode": "dark", "language": "en", "fullscreen": True}, "Fullscreen did not preserve other preferences")
    status, _, body = host.request(
        "/api/command", method="POST",
        value={"projectGeneration": 9999, "command": {"type": "finish_onboarding"}},
    )
    require(status == 200 and json.loads(body)["state"]["onboardingComplete"] is True, "Unable to finish onboarding without an open project")
    require(json.loads(path.read_text()).get("onboarding_complete") is True, "Guide dismissal was not persisted")
    original = path.read_bytes()
    status, _, _ = host.request(
        "/api/command", method="POST",
        value={"command": {"type": "language", "language": "unknown"}},
    )
    require(status == 400 and path.read_bytes() == original, "Invalid language mutated settings")
    status, _, _ = host.request(
        "/api/command", method="POST",
        value={"command": {"type": "appearance", "mode": "unknown"}},
    )
    require(status == 400 and path.read_bytes() == original, "Invalid appearance mutated settings")
    print("PASS global appearance/language defaults, validation, and persistence", flush=True)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target" / "debug" / ("folder.exe" if os.name == "nt" else "folder"))
    arguments = parser.parse_args()
    binary = arguments.binary.resolve()
    require(binary.is_file(), f"Browser executable does not exist: {binary}")
    with tempfile.TemporaryDirectory(prefix="folder-browser-smoke-") as temporary:
        host = BrowserHost(binary, Path(temporary))
        try:
            host.start()
            verify_assets(host)
            state = host.initial_state()
            verify_boundaries(host, state)
            verify_malformed_requests(host)
            verify_appearance(host)
            require(not list(host.directory.rglob(".dit-folder")), "Smoke test unexpectedly created project metadata")
            host.shutdown()
            print("PASS bounded shutdown and listening-port cleanup", flush=True)
        except BaseException:
            diagnostics = host.diagnostics()
            if diagnostics:
                print(diagnostics, file=sys.stderr)
            raise
        finally:
            host.cleanup()
        # A fresh ephemeral port must still pick up the saved explicit choice.
        restored = BrowserHost(binary, Path(temporary))
        try:
            restored.start()
            state = restored.initial_state()
            require(state.get("appearance") == {"mode": "dark", "language": "en", "fullscreen": True, "error": None}, "Appearance was lost across host/browser-origin restart")
            require(state.get("onboardingComplete") is True, "Onboarding repeated on a fresh loopback origin")
            restored.shutdown()
            print("PASS appearance and language restored in a new host session", flush=True)
        finally:
            restored.cleanup()
    return 0


def interrupt_program(_signal, _frame) -> None:
    raise KeyboardInterrupt


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, interrupt_program)
    try:
        sys.exit(main())
    except (AssertionError, OSError, TimeoutError, subprocess.SubprocessError, http.client.HTTPException, json.JSONDecodeError) as error:
        print(f"Browser smoke failed: {error}", file=sys.stderr)
        sys.exit(1)
    except KeyboardInterrupt:
        sys.exit(130)
