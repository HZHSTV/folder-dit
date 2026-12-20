#!/usr/bin/env python3
"""Verify optional LAN sharing using a temporary project and two HTTP clients.

Requires one private IPv4 interface. No original media or normal user settings are
used. This verifies protocol/permissions on this computer, not a second device's
firewall or browser. The share listener is always stopped in cleanup.
"""
from __future__ import annotations

import argparse
import base64
import http.client
import json
import os
from pathlib import Path
import tempfile
import time
from urllib.parse import parse_qs, urlsplit

from browser_smoke import BrowserHost, ROOT, require


def request(origin: str, token: str, path: str, value=None, headers=None):
    address = urlsplit(origin)
    connection = http.client.HTTPConnection(address.hostname, address.port, timeout=5)
    fields = {"Authorization": f"Bearer {token}", "Origin": origin, "Sec-Fetch-Site": "same-origin"}
    fields.update(headers or {})
    body = None
    if value is not None:
        fields["Content-Type"] = "application/json"
        body = json.dumps(value).encode()
    try:
        connection.request("POST" if value is not None else "GET", path, body, fields)
        response = connection.getresponse()
        data = response.read(8 * 1024 * 1024)
        return response.status, json.loads(data) if response.getheader("Content-Type", "").startswith("application/json") else {"error": data.decode("utf-8", errors="replace")}
    finally:
        connection.close()


def snapshot(origin: str, token: str):
    status, data = request(origin, token, "/api/state")
    require(status == 200, f"State request failed: {status}")
    require(type(data.get("stateRevision")) is int and data["stateRevision"] >= 0, "State response omitted its version")
    require(data["state"] is None or data["stateRevision"] > 0, "Present state has no version")
    return data


def command(origin: str, token: str, state: dict, session: dict, value: dict, selected=None):
    result = request(origin, token, "/api/command", {
        "command": value,
        "projectGeneration": state["projectGeneration"],
        "expectedSelection": state["selected"] if selected is None else selected,
        "commandRevision": session["commandRevision"],
    })
    if result[0] == 200:
        require(type(result[1].get("stateRevision")) is int and result[1]["stateRevision"] > 0, "Command response omitted its state version")
    return result


def verify_map_search(origin: str, token: str, query: str, indices: list[int]):
    before = snapshot(origin, token)
    state = before["state"]
    search = {"projectGeneration": state["projectGeneration"], "mapRevision": state["mapRevision"],
              "filters": {"expression": {"op": "filter", "filters": {"query": query}}}}
    status, result = request(origin, token, "/api/map/search", search)
    require(status == 200 and result == {"indices": indices} and all(type(i) is int for i in result["indices"]),
            "Video Map search returned unexpected indices or extra data")
    status, failure = request(origin, token, "/api/map/search",
                              {**search, "mapRevision": str(int(state["mapRevision"]) - 1)})
    require(status == 400 and failure.get("error") == "视频地图已更新，请等待界面刷新后重试",
            "Video Map search did not reject the stale revision with its actionable error")
    after = snapshot(origin, token)
    for key in ("filters", "filterRevision", "visibleIndices", "selected"):
        require(after["state"][key] == state[key], f"Video Map search changed shared {key}")
    require(after["session"]["commandRevision"] == before["session"]["commandRevision"],
            "Video Map search advanced the shared command revision")


def wait_for_project(host: BrowserHost, item_count: int = 2):
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        value = snapshot(host.origin, host.token)
        state = value["state"]
        if (state and state["projectRoot"] and not state["scanning"] and len(state["items"]) == item_count
                and all(item["durationState"] != "loading" for item in state["items"])):
            return value
        time.sleep(0.05)
    raise AssertionError("Temporary project failed to load")


def run(binary: Path, native: bool = False):
    with tempfile.TemporaryDirectory(prefix="folder-collaboration-smoke-") as directory:
        root = Path(directory)
        project = root / "media"
        project.mkdir()
        # A tiny valid image fixture, duplicated under distinct source paths.
        image = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==")
        for name in ("one.png", "two.png"):
            (project / name).write_bytes(image)
        host = BrowserHost(binary, root, project, native=native)
        try:
            host.start()
            initial = wait_for_project(host)
            require(initial["session"]["role"] == "host" and not initial["session"]["sharing"], "Sharing was enabled by default")
            addresses = initial["session"]["addresses"]
            require(bool(addresses), "No private IPv4 interface is available; LAN smoke test cannot run")
            for address in ("0.0.0.0", "127.0.0.1", "8.8.8.8", "::"):
                status, _ = request(host.origin, host.token, "/api/sharing", {"enabled": True, "address": address})
                require(status == 400, "Invalid sharing interface was accepted")
            status, sharing = request(host.origin, host.token, "/api/sharing", {"enabled": True, "address": addresses[0]})
            require(status == 200 and sharing["sharing"], "Unable to start LAN sharing")
            require(type(sharing.get("stateRevision")) is int and sharing["stateRevision"] >= initial["stateRevision"], "Sharing response omitted its state version")
            invitation = urlsplit(sharing["inviteUrl"])
            origin = f"{invitation.scheme}://{invitation.netloc}"
            token = parse_qs(invitation.fragment)["token"][0]
            require(token != host.token, "Guest token equals owner token")
            guest = snapshot(origin, token)
            require(guest["session"]["role"] == "guest" and guest["session"]["inviteUrl"] is None and guest["session"]["addresses"] == [], "Guest received host capabilities")
            def check_guest_paths(value):
                require("onboardingComplete" not in value["state"], "Guest received owner onboarding status")
                require(not {"packageManager", "installCommand", "installLog", "installStatus", "windowsBuild"}.intersection(value["state"]["mediaTools"]), "Guest received installation details")
                require(value["state"]["projectRoot"] == project.name, "Guest did not receive the project display name")
                require(all(path not in json.dumps(value) for path in (str(root), str(root.resolve()))), "Guest response exposed a host absolute path")
                require([item["path"] for item in value["state"]["items"]] == ["one.png", "two.png"], "Guest relative media paths changed")
            check_guest_paths(guest)
            require(Path(initial["state"]["projectRoot"]) == project.resolve(), "Owner project root was redacted")
            status, poll = request(origin, token, "/api/poll?after=0")
            require(status == 200, "Guest poll failed")
            check_guest_paths(poll)
            require(type(poll.get("stateRevision")) is int and guest["stateRevision"] <= poll["stateRevision"] <= poll["revision"], "Poll conflated state version and image cursor")
            status, no_delta = request(origin, token, "/api/poll?after=9007199254740991")
            require(status == 200 and no_delta["state"] is None and no_delta["images"] == [], "Caught-up poll unexpectedly returned a delta")
            require(no_delta["stateRevision"] >= poll["stateRevision"] and no_delta["revision"] >= no_delta["stateRevision"], "Empty poll lost its current state version")
            for session_origin, session_token in ((host.origin, host.token), (origin, token)):
                status, flat = request(session_origin, session_token, "/api/session")
                require(status == 200 and type(flat.get("stateRevision")) is int and flat["stateRevision"] > 0, "Flat session omitted its state version")
                require(snapshot(session_origin, session_token)["stateRevision"] >= flat["stateRevision"], "Session version came from a future state")
            for target, wrong_token in ((origin, host.token), (host.origin, token)):
                status, _ = request(target, wrong_token, "/api/state")
                require(status == 401, "A token crossed listener roles")
            for header in ({"Origin": "https://example.invalid"}, {"Host": "example.invalid"}, {"Sec-Fetch-Site": "cross-site"}):
                status, _ = request(origin, token, "/api/state", headers=header)
                require(status == 403, "Guest origin protection failed")
            for kind in ("trash", "shortcut", "save_rule", "execute_organization", "appearance", "language", "finish_onboarding", "check_media_tools", "install_media_tools", "playback_speed", "preview_width", "dialog", "open_project", "shutdown"):
                status, _ = command(origin, token, guest["state"], guest["session"], {"type": kind})
                require(status == 400, f"Guest command was not restricted: {kind}")
            for audio_command in ({"type": "toggle_preview_mute"}, {"type": "preview_volume", "volume": 85}):
                status, rejected = command(origin, token, guest["state"], guest["session"], audio_command)
                require(status == 400 and rejected.get("error") == "此操作只能由主机执行", "Guest could change host audio")
            for path, value in (("/api/action", {"name": "shutdown"}), ("/api/sharing", {"enabled": False})):
                status, _ = request(origin, token, path, value)
                require(status == 404, "Guest accessed an owner endpoint")
            print("PASS default-off sharing, private binding, separate tokens, origin checks, and guest permissions", flush=True)

            # A fresh transport revision must not replace a draft's filter baseline.
            current = snapshot(host.origin, host.token)
            previous_filter_revision = current["state"]["filterRevision"]
            filter_command = {"type": "filters", "query": "one", "tagQuery": "", "dateFrom": "", "dateTo": ""}
            status, filtered = command(host.origin, host.token, current["state"], current["session"],
                                       {**filter_command, "expectedRevision": previous_filter_revision})
            require(status == 200 and filtered["state"]["filters"]["query"] == "one", "Guarded owner filter failed")
            # Map searches use per-client criteria even while a different shared library
            # filter is active. The name matches two.png, but images have no map indices.
            for target_origin, target_token in ((host.origin, host.token), (origin, token)):
                verify_map_search(target_origin, target_token, "two", [])
            print("PASS read-only owner and guest map searches, video-only results, and stale map revisions", flush=True)

            for target_origin, target_token in ((host.origin, host.token), (origin, token)):
                for guard in ({}, {"expectedRevision": None}, {"expectedRevision": previous_filter_revision}):
                    current = snapshot(target_origin, target_token)
                    status, failure = command(target_origin, target_token, current["state"], current["session"],
                                        {**filter_command, "query": "two", **guard})
                    require(status == 400, "Missing, null, or stale filter baseline was accepted")
                    if guard.get("expectedRevision") == previous_filter_revision:
                        require(failure.get("error") == "筛选条件已在其他窗口更新，请重新加载后再应用",
                                "Stale filter draft lost its actionable error")
                    unchanged = snapshot(target_origin, target_token)
                    for key in ("filters", "filterRevision", "selected", "sourceTape"):
                        require(unchanged["state"][key] == current["state"][key], f"Rejected filter baseline changed {key}")
                    require(unchanged["session"]["commandRevision"] == current["session"]["commandRevision"],
                            "Rejected filter baseline changed the transport revision")
            current = snapshot(origin, token)
            status, guest = command(origin, token, current["state"], current["session"],
                                    {**filter_command, "query": "", "expectedRevision": current["state"]["filterRevision"]})
            require(status == 200 and len(guest["state"]["visibleIndices"]) == 2, "Guarded guest clear did not restore media")
            print("PASS required filter baselines, independent stale-draft guards, and valid guest clear", flush=True)

            # An obsolete timeline has a fixed, path-free retry message too.
            status, tape = command(host.origin, host.token, guest["state"], guest["session"],
                                   {"type": "playback_mode", "mode": "source_tape"})
            require(status == 200, "Unable to select Source Tape mode")
            status, failure = command(origin, token, tape["state"], tape["session"],
                                      {"type": "source_tape_seek", "seconds": 0, "revision": "0" * 64})
            require(status == 400 and failure.get("error") == "源磁带已更新，请等待界面刷新后重试",
                    "Guest lost the actionable stale-tape error")
            status, _ = command(host.origin, host.token, tape["state"], tape["session"],
                                {"type": "playback_mode", "mode": "clip"})
            require(status == 200, "Unable to restore clip mode")
            guest = snapshot(origin, token)
            print("PASS guest stale-filter and stale-tape messages with current transport guards", flush=True)

            status, selected = command(origin, token, guest["state"], guest["session"], {"type": "select", "index": 0})
            require(status == 200 and selected["state"]["selected"] == 0, "Guest selection was not synchronized")
            check_guest_paths(selected)
            state = selected["state"]
            drop = {"type": "map_reclassify", "index": 1, "mediaId": state["items"][1]["mediaId"],
                    "projectGeneration": state["projectGeneration"], "expectedRevision": state["mapRevision"],
                    "assignments": [["category", None]]}
            status, rejected = command(origin, token, state, selected["session"], drop)
            require(status == 400 and rejected.get("error") == "请先选择要拖动的视频", "Guest drop accepted an unselected item")
            status, rejected = command(origin, token, state, selected["session"], drop, selected=1)
            require(status == 400 and rejected.get("error") == "所选素材已改变，请等待界面刷新后重试", "Guest drop bypassed the IPC selection check")
            # Opening and canceling the host-only proxy panel must not stale a
            # guest's otherwise-current metadata edit. No native picker opens.
            owner = snapshot(host.origin, host.token)
            for kind in ("open_proxy_dialog", "close_proxy_dialog"):
                status, owner = command(host.origin, host.token, owner["state"], owner["session"], {"type": kind})
                require(status == 200, f"Host proxy-panel command failed: {kind}")
                require(owner["session"]["commandRevision"] == selected["session"]["commandRevision"], f"Host proxy-panel bookkeeping advanced the shared revision: {kind}")
            status, dated = command(origin, token, selected["state"], selected["session"], {"type": "manual_date", "value": "20261101"})
            require(status == 200 and dated["state"]["items"][0]["manualDate"] == "20261101", "Guest metadata edit failed")
            owner = snapshot(host.origin, host.token)
            require(owner["state"]["items"][0]["manualDate"] == "20261101", "Owner did not receive guest metadata")
            status, newer = command(host.origin, host.token, owner["state"], owner["session"], {"type": "select", "index": 1})
            require(status == 200 and newer["state"]["selected"] == 1, "Owner selection failed")
            status, _ = command(origin, token, dated["state"], dated["session"], {"type": "manual_date", "value": "20260101"})
            require(status == 400, "Stale collaborator revision overwrote data")
            status, _ = command(origin, token, newer["state"], newer["session"], {"type": "manual_date", "value": "20260101"}, selected=0)
            require(status == 400, "Stale selected item overwrote another item's data")
            verify = snapshot(origin, token)
            require(verify["state"]["items"][1]["manualDate"] is None, "Wrong source received metadata")
            require(verify["session"]["commandRevision"] == newer["session"]["commandRevision"], "Rejected stale selection advanced the shared revision")
            for _ in range(3):
                # This passes HTTP permissions and guards but fails IPC decoding.
                status, _ = command(origin, token, newer["state"], newer["session"], {"type": "manual_date", "value": 42})
                require(status == 400, "Malformed metadata command was accepted")
                require(snapshot(origin, token)["session"]["commandRevision"] == newer["session"]["commandRevision"], "Invalid command disrupted other clients' revision guards")
            # An image has no valid export range, so this owner action rejects
            # before opening a picker. Its failure must also retain the revision.
            status, failure = request(host.origin, host.token, "/api/action", {
                "name": "exportRange", "projectGeneration": newer["state"]["projectGeneration"],
                "expectedSelection": newer["state"]["selected"], "commandRevision": newer["session"]["commandRevision"],
            })
            require(status == 400 and "I / O" in failure.get("error", ""), "Invalid native export did not reject before its picker")
            require(snapshot(origin, token)["session"]["commandRevision"] == newer["session"]["commandRevision"], "Failed native action advanced the shared revision")
            status, recovered = command(origin, token, newer["state"], newer["session"], {"type": "select", "index": 0})
            require(status == 200 and recovered["state"]["selected"] == 0, "Rejected commands invalidated another client's valid edit")
            require(recovered["session"]["commandRevision"] == newer["session"]["commandRevision"] + 1, "Successful command did not advance the shared revision exactly once")
            # Project-default proxy selection is a real native-action path that
            # needs no picker. Its response must make the next edit usable
            # immediately, without an intervening state request or poll.
            status, action = request(host.origin, host.token, "/api/action", {
                "name": "chooseProxyLocation", "useProject": True,
                "projectGeneration": recovered["state"]["projectGeneration"],
                "expectedSelection": recovered["state"]["selected"],
                "commandRevision": recovered["session"]["commandRevision"], "locale": "en",
            })
            require(status == 200 and action.get("session", {}).get("commandRevision") == recovered["session"]["commandRevision"] + 1, "Native action omitted its completed session revision")
            require(type(action.get("stateRevision")) is int and action["stateRevision"] > recovered["stateRevision"], "Native action omitted its completed state version")
            status, followed = command(origin, token, action["state"], action["session"], {"type": "manual_date", "value": "20261101"})
            require(status == 200, "Immediate edit after a native action was rejected")
            check_guest_paths(followed)
            require(followed["session"]["sharing"] and snapshot(origin, token)["session"]["sharing"], "Ordinary metadata edits revoked the invitation")
            require(all((project / name).read_bytes() == image for name in ("one.png", "two.png")), "Collaboration changed source media")
            print("PASS synchronized selection, persisted guest edits, rejected-command revision isolation, and unchanged source media", flush=True)

            # A same-folder rescan creates a new indexed-source generation even
            # when paths stay unchanged. Previous invitations must not regain
            # access by fetching the newer generation after refresh.
            for changed_sources in (False, True):
                if changed_sources:
                    # Four black 16×16 MPEG-1 frames at 25 fps. A ready-made bitstream
                    # keeps this smoke independent of an FFmpeg fixture-generation step.
                    (project / "three.mpg").write_bytes(base64.b64decode(
                        "AAABswEAEBP//+AYAAABuAAIAEAAAAEAAA//+AAAAQET+H0pSIgAAAEAAFf/+IAAAAEBEnAAAAEAAJf/+IAAAAEBEnAAAAEAANf/+IAAAAEBEnA="))
                owner = snapshot(host.origin, host.token)
                status, refreshed = command(host.origin, host.token, owner["state"], owner["session"], {"type": "refresh"})
                require(status == 200 and not refreshed["session"]["sharing"], "Same-folder refresh retained its invitation")
                require(refreshed["state"]["projectRoot"] == owner["state"]["projectRoot"] and refreshed["state"]["projectGeneration"] != owner["state"]["projectGeneration"], "Refresh did not create a new same-project generation")
                try:
                    status, _ = request(origin, token, "/api/state")
                    require(status in (401, 403), "Old invitation exposed the rescanned project")
                except (OSError, http.client.HTTPException):
                    pass
                wait_for_project(host, 3 if changed_sources else 2)
                status, sharing = request(host.origin, host.token, "/api/sharing", {"enabled": True, "address": addresses[0]})
                require(status == 200 and sharing["sharing"], "Unable to share the rescanned project")
                invitation = urlsplit(sharing["inviteUrl"])
                origin = f"{invitation.scheme}://{invitation.netloc}"
                old_token = token
                token = parse_qs(invitation.fragment)["token"][0]
                require(token != old_token, "Rescanned project reused the previous invitation token")
                status, _ = request(origin, old_token, "/api/state")
                require(status == 401, "Old invitation authorized the new sharing listener")
                rescanned = snapshot(origin, token)
                require(rescanned["session"]["sharing"], "New invitation cannot read the rescanned project")
                if changed_sources:
                    index = next(item["index"] for item in rescanned["state"]["items"] if item["path"] == "three.mpg")
                    require(index > 0, "Map search fixture lost its index within mixed media")
                    for target_origin, target_token in ((host.origin, host.token), (origin, token)):
                        verify_map_search(target_origin, target_token, "three", [index])
            (project / "three.mpg").unlink()
            print("PASS same-folder rescan revocation with unchanged and changed indexed sources", flush=True)

            # Guest departure must not trigger the owner's eight-second shutdown.
            status, _ = request(origin, token, "/api/disconnect", {"token": token})
            require(status == 200, "Guest disconnect failed")
            time.sleep(8.5)
            require(host.process.poll() is None, "Departing guest shut down the host")
            stopped_status, stopped = request(host.origin, host.token, "/api/sharing", {"enabled": False})
            require(stopped_status == 200 and not stopped["sharing"], "Unable to revoke sharing")
            try:
                status, _ = request(origin, token, "/api/state")
                require(status in (401, 403), "Revoked session still returned data")
            except (OSError, http.client.HTTPException):
                pass
            status, replacement = request(host.origin, host.token, "/api/sharing", {"enabled": True, "address": addresses[0]})
            require(status == 200 and replacement["inviteUrl"] != sharing["inviteUrl"], "Restarted sharing reused an invitation")
            new_invitation = urlsplit(replacement["inviteUrl"])
            new_origin = f"{new_invitation.scheme}://{new_invitation.netloc}"
            new_token = parse_qs(new_invitation.fragment)["token"][0]
            status, _ = request(new_origin, token, "/api/state")
            require(status == 401, "Old token authorized a new sharing session")
            # Browser-only hosts stop after owner departure; native windows own their lifetime.
            status, _ = request(host.origin, host.token, "/api/disconnect", {"token": host.token})
            require(status == 200, "Owner disconnect failed")
            deadline = time.monotonic() + (3 if native else 12)
            while host.process.poll() is None and time.monotonic() < deadline:
                try:
                    request(new_origin, new_token, "/api/poll?after=0")
                except (OSError, http.client.HTTPException):
                    pass
                time.sleep(0.1)
            if native:
                require(host.process.poll() is None, "Companion browser departure stopped the native host")
                snapshot(host.origin, host.token)
                host.shutdown()
                print("PASS native lifetime survives companion browser departure; explicit shutdown cleans up", flush=True)
            else:
                require(host.process.poll() == 0, "Guest traffic kept a departed owner session alive")
            print("PASS guest departure isolation, invitation revocation/rotation, and owner shutdown", flush=True)
        finally:
            host.cleanup()
        reopened = BrowserHost(binary, root, project, native=native)
        try:
            reopened.start()
            restored = wait_for_project(reopened)
            require(restored["state"]["items"][0]["manualDate"] == "20261101", "Guest edit was not persisted across restart")
            require(not restored["session"]["sharing"], "Sharing remained enabled across restart")
            reopened.shutdown()
            print("PASS guest metadata persistence and sharing reset after restart", flush=True)
        finally:
            reopened.cleanup()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target" / "debug" / ("folder.exe" if os.name == "nt" else "folder"))
    parser.add_argument("--native", action="store_true", help="Exercise the GPUI host (requires a graphical desktop)")
    options = parser.parse_args()
    run(options.binary.resolve(), native=options.native)


if __name__ == "__main__":
    main()
