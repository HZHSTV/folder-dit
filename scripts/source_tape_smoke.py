#!/usr/bin/env python3
"""Exercise Source Tape through the compiled owner and LAN guest HTTP APIs.

Creates two silent H.264 clips with different durations in an isolated temporary
project. Requires FFmpeg/ffprobe/ffplay and a private IPv4 interface. Verifies the
host's proxy-backed playback intent, cross-source seeking, conflict guards, and
saved mode without opening a browser or touching real project/settings files.
"""
from __future__ import annotations

import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
from urllib.parse import parse_qs, urlsplit
import json

from browser_smoke import BrowserHost, ROOT, require
from collaboration_smoke import command, request, snapshot


def generate_clip(path: Path, color: str, duration: int) -> None:
    executable = os.environ.get("FOLDER_FFMPEG") or shutil.which("ffmpeg")
    require(bool(executable), "FFmpeg is required for the Source Tape smoke test")
    subprocess.run(
        [str(executable), "-nostdin", "-hide_banner", "-loglevel", "error", "-f", "lavfi",
         "-i", f"color=c={color}:s=96x64:r=24:d={duration}", "-an", "-c:v", "libx264",
         "-pix_fmt", "yuv420p", "-threads", "1", str(path)],
        check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, timeout=25,
    )


def wait_for(origin: str, token: str, predicate, description: str, timeout: float = 20):
    deadline = time.monotonic() + timeout
    latest = None
    while time.monotonic() < deadline:
        latest = snapshot(origin, token)
        if latest["state"] and predicate(latest["state"]):
            return latest
        time.sleep(0.05)
    state = latest["state"] if latest else {}
    # Only display bounded diagnostics; invitations and bearer tokens stay private.
    detail = {name: state.get(name) for name in ("message", "scanning", "selected", "preview", "mediaTools")}
    raise AssertionError(f"Timed out waiting for {description}: {detail}")


def send(origin: str, token: str, value: dict):
    current = snapshot(origin, token)
    status, result = command(origin, token, current["state"], current["session"], value)
    require(status == 200, f"{value['type']} failed: {result.get('error', status)}")
    return result


def seek(origin: str, token: str, seconds: float):
    current = snapshot(origin, token)
    return send(origin, token, {
        "type": "source_tape_seek", "seconds": seconds,
        "revision": current["state"]["sourceTape"]["revision"],
    })


def run(binary: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="folder-source-tape-smoke-") as directory:
        root = Path(directory)
        project = root / "media"
        metadata = project / ".dit-folder"
        metadata.mkdir(parents=True)
        config = metadata / "config.json"
        config.write_text(json.dumps({
            "version": 1, "autoplay": False, "file_view": "list",
            "video": {"decode": "software", "encode": "software"},
            "proxy": {"directory": ".dit-folder/proxies", "idle_render": False},
        }), encoding="utf-8")
        first = project / "01-first.mp4"
        second = project / "02-second.mp4"
        generate_clip(first, "red", 3)
        generate_clip(second, "blue", 5)
        originals = {path: hashlib.sha256(path.read_bytes()).hexdigest() for path in (first, second)}
        host = BrowserHost(binary, root, project)
        try:
            host.start()
            initial = wait_for(host.origin, host.token, lambda state:
                not state["scanning"] and len(state.get("sourceTape", {}).get("segments", [])) == 2
                and not state["mediaTools"]["checking"] and not state["mediaTools"]["error"],
                "both clips and media tools to become ready")
            require(initial["state"]["preferences"]["playbackMode"] == "clip", "Missing playback_mode did not default to clip")
            tape = initial["state"]["sourceTape"]
            segments = tape["segments"]
            require(len(tape["revision"]) == 64, "Tape revision is missing")
            require(abs(segments[0]["duration"] - 3) < 0.1 and abs(segments[1]["duration"] - 5) < 0.1, "Fixture durations/order were not preserved")
            require(abs(tape["duration"] - 8) < 0.1 and tape["excludedCount"] == 0, "Aggregate tape duration is incorrect")
            first_index, second_index = segments[0]["index"], segments[1]["index"]
            second_start = segments[1]["start"]
            require(abs(second_start - segments[0]["duration"]) < 0.001, "Tape segments have a gap")
            enabled = send(host.origin, host.token, {"type": "playback_mode", "mode": "source_tape"})
            require(enabled["state"]["preferences"]["playbackMode"] == "source_tape", "Host did not change playback mode")
            require(json.loads(config.read_text())["playback_mode"] == "source_tape", "Playback mode was not saved")
            addresses = enabled["session"]["addresses"]
            require(bool(addresses), "A private IPv4 interface is required for guest Source Tape coverage")
            status, sharing = request(host.origin, host.token, "/api/sharing", {"enabled": True, "address": addresses[0]})
            require(status == 200, f"Unable to enable sharing: {sharing.get('error', status)}")
            invite = urlsplit(sharing["inviteUrl"])
            guest_origin = f"{invite.scheme}://{invite.netloc}"
            guest_token = parse_qs(invite.fragment)["token"][0]
            guest = snapshot(guest_origin, guest_token)
            status, _ = command(guest_origin, guest_token, guest["state"], guest["session"], {"type": "playback_mode", "mode": "clip"})
            require(status == 400 and json.loads(config.read_text())["playback_mode"] == "source_tape", "Guest changed the host's saved playback mode")
            print("PASS two real source durations, contiguous tape, host mode persistence, and guest settings restriction", flush=True)

            # A boundary belongs to the next source; a paused seek stays paused.
            boundary = seek(guest_origin, guest_token, second_start)
            require(boundary["state"]["selected"] == second_index, "Boundary seek selected the wrong source")
            require(not boundary["state"]["preview"]["playing"] and abs(boundary["state"]["preview"]["seconds"]) < 0.1, "Boundary seek changed pause intent or source time")
            paused = seek(guest_origin, guest_token, 0.75)
            require(paused["state"]["selected"] == first_index, "Backward tape seek selected the wrong source")
            require(not paused["state"]["preview"]["playing"] and abs(paused["state"]["preview"]["seconds"] - 0.75) < 0.1, "Paused tape seek did not preserve source time")
            send(guest_origin, guest_token, {"type": "toggle_playback"})
            wait_for(guest_origin, guest_token, lambda state: state["selected"] == first_index and state["preview"]["playing"], "first source playback")
            seek(guest_origin, guest_token, second_start + 0.5)
            playing = wait_for(guest_origin, guest_token, lambda state: state["selected"] == second_index and state["preview"]["playing"], "playing cross-source tape seek")
            require(0.5 <= playing["state"]["preview"]["seconds"] < 2.0, "Playing tape seek used aggregate time as source time")
            send(guest_origin, guest_token, {"type": "toggle_playback"})
            paused = wait_for(guest_origin, guest_token, lambda state: not state["preview"]["playing"], "playback pause")
            require(paused["state"]["selected"] == second_index, "Pausing changed the selected source")
            owner = snapshot(host.origin, host.token)
            require(owner["state"]["selected"] == second_index and not owner["state"]["preview"]["playing"], "Owner did not receive guest tape playback state")
            require(any((metadata / "proxies").rglob("*.ts")), "Host playback did not generate proxy chunks")
            print("PASS guest cross-segment/boundary seeks, original source indices, paused/playing intent, and host-generated proxies", flush=True)

            old_revision = owner["state"]["sourceTape"]["revision"]
            filtered = send(host.origin, host.token, {"type": "filters", "query": "02-second", "tagQuery": "", "dateFrom": "", "dateTo": "",
                                                   "expectedRevision": owner["state"]["filterRevision"]})
            filtered_tape = filtered["state"]["sourceTape"]
            require(len(filtered_tape["segments"]) == 1 and filtered_tape["segments"][0]["index"] == second_index, "Tape did not follow filtered media order")
            require(filtered_tape["revision"] != old_revision, "Filtering did not invalidate the tape revision")
            current = snapshot(guest_origin, guest_token)
            before = current["state"]["preview"]["seconds"]
            # Fresh collaboration revision isolates the tape-identity guard.
            status, stale = command(guest_origin, guest_token, current["state"], current["session"], {"type": "source_tape_seek", "seconds": 0.1, "revision": old_revision})
            require(status == 400, "A stale filtered tape was accepted")
            unchanged = snapshot(guest_origin, guest_token)
            require(unchanged["state"]["selected"] == second_index and abs(unchanged["state"]["preview"]["seconds"] - before) < 0.05, "Rejected tape seek changed playback state")
            updated = seek(guest_origin, guest_token, 1.25)
            require(updated["state"]["selected"] == second_index and abs(updated["state"]["preview"]["seconds"] - 1.25) < 0.1, "Current filtered tape seek did not map to source time")
            for path, digest in originals.items():
                require(hashlib.sha256(path.read_bytes()).hexdigest() == digest, "Source Tape modified original media")
            host.shutdown()
            print("PASS stale tape rejection after filtering, fresh filtered seek, and unchanged source files", flush=True)
        except BaseException:
            diagnostics = host.diagnostics()
            if diagnostics:
                print(diagnostics)
            raise
        finally:
            host.cleanup()
        reopened = BrowserHost(binary, root, project)
        try:
            reopened.start()
            restored = wait_for(reopened.origin, reopened.token, lambda state: state.get("preferences", {}).get("playbackMode") == "source_tape" and not state["scanning"], "saved Source Tape mode after restart")
            require(not restored["session"]["sharing"], "Restart unexpectedly reopened LAN sharing")
            reopened.shutdown()
            print("PASS Source Tape mode restored across host restart", flush=True)
        finally:
            reopened.cleanup()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target" / "debug" / ("folder.exe" if os.name == "nt" else "folder"))
    options = parser.parse_args()
    run(options.binary.resolve())


if __name__ == "__main__":
    main()
