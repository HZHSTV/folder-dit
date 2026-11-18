#!/usr/bin/env python3
"""Exercise compiled-host advanced filters with temporary FFmpeg fixtures.

Requires working ffmpeg/ffprobe/ffplay tools. Uses only Python's standard library,
isolated app settings, and generated media; no LAN listener or real project is used.
"""
from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

from browser_smoke import BrowserHost, ROOT, require


def snapshot(host: BrowserHost) -> dict:
    status, _, body = host.request("/api/state")
    require(status == 200, f"State request failed: {status}")
    return json.loads(body)


def command(host: BrowserHost, value: dict, scope: dict | None = None, expected=200) -> dict:
    scope = scope or snapshot(host)
    if value["type"] in ("save_rule", "delete_rule") and "expectedRevision" not in value:
        value = {**value, "expectedRevision": scope["state"]["rulesRevision"]}
    status, _, body = host.request("/api/command", method="POST", value={
        "command": value,
        "projectGeneration": scope["state"]["projectGeneration"],
        "expectedSelection": scope["state"]["selected"],
        "commandRevision": scope["session"]["commandRevision"],
    }, timeout=15)
    result = json.loads(body)
    require(status == expected, f"{value['type']} returned {status}: {result.get('error', '')}")
    return result


def empty_filters() -> dict:
    return {"query": "", "tagQuery": "", "dateFrom": "", "dateTo": "", "advanced": {
        "mediaType": "all", "durationMin": None, "durationMax": None,
        "durationMinExclusive": False, "durationMaxExclusive": False,
        "resolution": "all", "frameRateMin": None, "frameRateMax": None,
        "frameRateMinExclusive": False, "frameRateMaxExclusive": False,
        "videoCodec": "", "audio": "all", "classification": "all",
    }}


def leaf(*, query="", tag="", advanced=None, date_from="") -> dict:
    criteria = empty_filters()
    criteria.update(query=query, tagQuery=tag, dateFrom=date_from)
    criteria["advanced"].update(advanced or {})
    return {"op": "filter", "filters": criteria}


def expression_filters(expression: dict) -> dict:
    return {**empty_filters(), "expression": expression}


def apply(host: BrowserHost, filters: dict, *, revision: str | None = None, expected=200) -> dict:
    current = snapshot(host)
    return command(host, {"type": "filters", **filters,
                         "expectedRevision": revision or current["state"]["filterRevision"]},
                   current, expected)


def visible(value: dict) -> list[int]:
    return value["state"]["visibleIndices"]


def wait_for_media(host: BrowserHost) -> dict:
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        result = snapshot(host)
        state = result.get("state")
        if state and state["mediaTools"]["error"]:
            raise AssertionError(f"Media tools unavailable: {state['mediaTools']['error']}")
        if (state and not state["scanning"] and len(state["items"]) == 4
                and all(item["durationState"] != "loading" for item in state["items"]
                        if item["mediaType"] == "video")
                and all(item["width"] and item["height"] for item in state["items"]
                        if item["mediaType"] == "image")):
            return result
        time.sleep(0.05)
    raise AssertionError("Temporary media metadata did not finish loading")


def create_video(path: Path, *, size: str, rate: int, seconds: int, audio: bool) -> None:
    args = [os.environ.get("FOLDER_FFMPEG", "ffmpeg"), "-v", "error", "-nostdin",
            "-f", "lavfi", "-i", f"color=c=blue:s={size}:r={rate}"]
    if audio:
        args += ["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=44100"]
    args += ["-t", str(seconds), "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"]
    args += ["-c:a", "aac"] if audio else ["-an"]
    subprocess.run([*args, str(path)], check=True, capture_output=True, timeout=30)


def check_expression_ingress(binary: Path, root: Path, revision: str) -> None:
    """Malformed expressions must not terminate the actual JSONL command loop."""
    environment = os.environ.copy()
    for key, name in [("FOLDER_PROJECT_REGISTRY", "ingress-registry.tsv"),
                      ("FOLDER_APPEARANCE_CONFIG", "ingress-appearance.json"),
                      ("FOLDER_MEDIA_TOOLS_CONFIG", "ingress-tools.json")]:
        environment[key] = str(root / name)
    requests = []
    for index, depth in enumerate([8, 32, 120, 2000]):
        # Build raw text rather than asking Python's recursive JSON encoder to
        # serialize the malicious depth. The last proposal is only ~40 KiB.
        expression = '{"op":"not","expr":' * depth + '{"op":"filter","filters":{}}' + '}' * depth
        requests.append('{"id":' + str(index * 2 + 1) + ',"command":{"type":"filters",'
                        '"query":"","tagQuery":"","dateFrom":"","dateTo":"",'
                        '"expectedRevision":' + json.dumps(revision) + ',"expression":'
                        + expression + '}}')
        requests.append(json.dumps({"id": index * 2 + 2, "command": {"type": "snapshot"}}))
    process = subprocess.run([str(binary), "ipc"], input="\n".join(requests) + "\n",
                             text=True, capture_output=True, env=environment, timeout=20)
    require(process.returncode == 0, f"Expression ingress terminated the IPC process: {process.stderr}")
    replies = [json.loads(line) for line in process.stdout.splitlines()]
    for request_id in [1, 3, 5]:
        result = next((reply for reply in replies if reply.get("id") == request_id), {})
        require(result.get("ok") is False and "64" in result.get("error", "")
                and "8" in result.get("error", ""), "Over-depth AST bypassed semantic validation")
    require(any(reply.get("id") == 0 and reply.get("ok") is False
                and "recursion limit exceeded" in reply.get("error", "") for reply in replies),
            "Deep JSON reached typed deserialization instead of failing bounded preparse")
    for request_id in [2, 4, 6, 8]:
        require(any(reply.get("id") == request_id and reply.get("ok") is True for reply in replies),
                f"IPC loop stopped responding after rejected expression (snapshot {request_id})")
    print("PASS expression depth rejection and continued JSONL command-loop liveness", flush=True)


def run(binary: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="folder-filters-smoke-") as directory:
        root = Path(directory)
        project = root / "media"
        project.mkdir()
        create_video(project / "alpha-one.mp4", size="640x360", rate=24, seconds=1, audio=True)
        create_video(project / "beta-two.mp4", size="1280x720", rate=30, seconds=2, audio=False)
        (project / "unknown.mp4").write_bytes(b"Invalid video fixture: metadata must remain unavailable.\n")
        (project / "still.png").write_bytes(base64.b64decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aU1sAAAAASUVORK5CYII="))
        metadata = project / ".dit-folder"
        metadata.mkdir()
        (metadata / "config.json").write_text(json.dumps({"version": 1, "autoplay": False}), encoding="utf-8")
        originals = {path: hashlib.sha256(path.read_bytes()).digest() for path in project.iterdir() if path.is_file()}
        host = BrowserHost(binary, root, project)
        try:
            host.start()
            initial = wait_for_media(host)
            require(initial["state"]["filters"] == empty_filters(), "Default filters were not empty")
            check_expression_ingress(binary, root, initial["state"]["filterRevision"])
            indices = {item["name"]: item["index"] for item in initial["state"]["items"]}
            alpha, beta = indices["alpha-one.mp4"], indices["beta-two.mp4"]
            require(len(visible(initial)) == 4, "Unfiltered media was excluded")
            require({segment["index"] for segment in initial["state"]["sourceTape"]["segments"]} == {alpha, beta},
                    "Source Tape included unavailable/nonvideo media")

            image_filters = empty_filters()
            image_filters["advanced"].update(mediaType="image", resolution="sd")
            require(visible(apply(host, image_filters)) == [indices["still.png"]],
                    "Scanned image dimensions were unavailable to resolution filters")
            image_filters["advanced"]["resolution"] = "full_hd"
            require(visible(apply(host, image_filters)) == [], "Image matched an incorrect resolution tier")
            apply(host, empty_filters())
            print("PASS scanned image dimensions and resolution filtering", flush=True)

            rule = command(host, {"type": "save_rule", "rule": {"id": 0, "tree": "category", "parent": None,
                          "name": "Chosen", "shortcut": None, "order": 0, "ignoreShortMedia": None}})
            tag_id = next(entry["id"] for entry in rule["state"]["rules"] if entry["name"] == "Chosen")
            command(host, {"type": "select", "index": alpha})
            command(host, {"type": "apply_tag", "id": tag_id})
            shot_rule = command(host, {"type": "save_rule", "rule": {"id": 0, "tree": "shot", "parent": None,
                               "name": "Wide", "shortcut": None, "order": 0, "ignoreShortMedia": None}})
            shot_id = next(entry["id"] for entry in shot_rule["state"]["rules"] if entry["name"] == "Wide")
            command(host, {"type": "apply_tag", "id": shot_id})
            combined = empty_filters()
            combined.update(query="alpha", tagQuery="Chosen")
            combined["advanced"].update(mediaType="video", durationMin=0.8, durationMax=1.3,
                                        resolution="sd", frameRateMin=24, frameRateMax=24,
                                        videoCodec="H264", audio="with", classification="marked")
            matched = apply(host, combined)
            require(visible(matched) == [alpha], "Combined advanced filters failed to select the expected source")
            require([segment["index"] for segment in matched["state"]["sourceTape"]["segments"]] == [alpha],
                    "Source Tape did not follow filtered source indices")
            combined["query"] = "beta"
            require(visible(apply(host, combined)) == [], "Filename and tag filters were ORed instead of ANDed")
            second = empty_filters()
            second["advanced"].update(mediaType="video", durationMin=1.8, durationMax=2.3,
                                      resolution="hd", frameRateMin=30, frameRateMax=30,
                                      audio="without", classification="unmarked")
            require(visible(apply(host, second)) == [beta], "Duration/resolution/FPS/audio/classification filters disagreed")
            print("PASS combined AND filters, exact frame-rate bounds, audio/classification, and tape source mapping", flush=True)

            strict = empty_filters()
            strict["query"] = "alpha"
            strict["advanced"].update(durationMin=1, durationMinExclusive=True)
            require(visible(apply(host, strict)) == [], "Strict duration >1 included the one-second clip")
            strict["advanced"]["durationMinExclusive"] = False
            require(visible(apply(host, strict)) == [alpha], "Inclusive duration >=1 excluded the one-second clip")
            strict["advanced"].update(frameRateMax=24, frameRateMaxExclusive=True)
            require(visible(apply(host, strict)) == [], "Strict FPS <24 included the 24fps clip")
            strict["advanced"]["frameRateMaxExclusive"] = False
            require(visible(apply(host, strict)) == [alpha], "Inclusive FPS <=24 excluded the 24fps clip")
            print("PASS strict and inclusive duration/FPS boundaries", flush=True)

            both_tags = expression_filters({"op": "and", "children": [leaf(tag="Chosen"), leaf(tag="Wide")]})
            require(visible(apply(host, both_tags)) == [alpha], "AND did not combine category and shot tags")
            missing_tag = expression_filters({"op": "and", "children": [leaf(tag="Chosen"), leaf(tag="Missing")]})
            require(visible(apply(host, missing_tag)) == [], "Tag AND accepted a missing tag")
            mixed = expression_filters({"op": "or", "children": [leaf(query="alpha"), leaf(advanced={"durationMin": 1.5})]})
            mixed_result = apply(host, mixed)
            require(set(visible(mixed_result)) == {alpha, beta}, "Mixed filename/duration OR failed")
            require({segment["index"] for segment in mixed_result["state"]["sourceTape"]["segments"]} == {alpha, beta},
                    "Source Tape ignored the mixed boolean expression")
            narrowed = expression_filters({"op": "and", "children": [leaf(advanced={"mediaType": "video"}),
                {"op": "or", "children": [leaf(tag="Chosen"), leaf(advanced={"frameRateMin": 30})]},
                {"op": "not", "expr": leaf(advanced={"audio": "with"})}]})
            require(visible(apply(host, narrowed)) == [beta], "Grouped AND/OR/NOT across filter types failed")
            unknown = expression_filters({"op": "not", "expr": leaf(advanced={"frameRateMin": 24})})
            negated = apply(host, unknown)
            require(set(visible(negated)) == {indices["still.png"], indices["unknown.mp4"]},
                    "NOT did not invert missing/nonvideo metadata predicates")
            require(negated["state"]["sourceTape"]["segments"] == [], "Invalid sources entered a negated filter's tape")
            old_revision = negated["state"]["filterRevision"]
            image_expression = expression_filters(leaf(advanced={"mediaType": "image"}))
            latest = apply(host, image_expression)
            apply(host, both_tags, revision=old_revision, expected=400)
            require(snapshot(host)["state"]["filters"] == latest["state"]["filters"], "Stale AST replaced newer filters")
            too_deep = leaf(query="alpha")
            for _ in range(8):
                too_deep = {"op": "not", "expr": too_deep}
            nested_leaf = leaf()
            nested_leaf["filters"]["expression"] = leaf(query="alpha")
            for malformed in [{"op": "and", "children": []}, {"op": "not", "expr": leaf(date_from="20261301")},
                              nested_leaf, too_deep]:
                apply(host, expression_filters(malformed), expected=400)
                require(snapshot(host)["state"]["filters"] == latest["state"]["filters"], "Invalid AST partly changed filters")
            contradictory_root = expression_filters(leaf(query="alpha"))
            contradictory_root["query"] = "beta"
            apply(host, contradictory_root, expected=400)
            require(snapshot(host)["state"]["filters"] == latest["state"]["filters"], "Nonempty AST root fields changed filters")
            print("PASS tag AND, mixed boolean groups, NOT unknown metadata, and stale/invalid AST rejection", flush=True)

            audio = empty_filters()
            audio["advanced"]["audio"] = "without"
            require(visible(apply(host, audio)) == [beta], "Unknown audio or image matched without-audio filter")
            cleared = apply(host, empty_filters())
            require(len(visible(cleared)) == 4, "Clear did not restore all media")
            before = cleared["state"]["filters"]
            invalid = empty_filters()
            invalid["advanced"].update(durationMin=4, durationMax=2)
            apply(host, invalid, expected=400)
            require(snapshot(host)["state"]["filters"] == before, "Invalid ranges partially changed filters")
            baseline = snapshot(host)["state"]["filterRevision"]
            newer = empty_filters()
            newer["query"] = "beta"
            applied = apply(host, newer)
            apply(host, empty_filters(), revision=baseline, expected=400)
            after = snapshot(host)
            require(after["state"]["filters"] == applied["state"]["filters"], "Stale draft overwrote a newer filter")
            for guard in ({}, {"expectedRevision": None}, {"expectedRevision": ""}):
                command(host, {"type": "filters", **empty_filters(), **guard}, after, expected=400)
                unchanged = snapshot(host)
                for key in ("filters", "filterRevision", "selected", "sourceTape"):
                    require(unchanged["state"][key] == after["state"][key], f"Rejected baseline changed {key}")
                require(unchanged["session"]["commandRevision"] == after["session"]["commandRevision"],
                        "Rejected baseline changed the command revision")
            # Legacy omitted advanced fields reset to defaults, and a guarded clear restores all sources.
            command(host, {"type": "filters", "query": "", "tagQuery": "", "dateFrom": "", "dateTo": "",
                          "expectedRevision": after["state"]["filterRevision"]})
            require(snapshot(host)["state"]["filters"] == empty_filters(), "Omitted advanced fields did not use defaults")
            require(all(hashlib.sha256(path.read_bytes()).digest() == digest for path, digest in originals.items()),
                    "Filtering modified original source media")
            host.shutdown()
            print("PASS missing-metadata exclusion, clear/defaults, atomic invalid/stale rejection, and unchanged sources", flush=True)
        finally:
            host.cleanup()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target" / "debug" / ("folder.exe" if os.name == "nt" else "folder"))
    options = parser.parse_args()
    run(options.binary.resolve())


if __name__ == "__main__":
    main()
