#!/usr/bin/env python3
"""Verify graph migration, scoped classification and reopen through the host.

Only generated videos and isolated settings are used. --directory retains a new
fixture directory for manually checking the native/browser Video Map afterwards.
"""
import argparse
import hashlib
import json
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import time

from browser_smoke import BrowserHost, ROOT, require
from filters_smoke import command, snapshot


def ready(host):
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        value = snapshot(host)
        state = value.get("state")
        if state and not state["scanning"] and len(state["items"]) == 3:
            require(not state["tagError"], str(state["tagError"]))
            return value
        time.sleep(.05)
    raise AssertionError("Project did not finish scanning")


def exercise(binary, directory):
    project = directory / "Sports meeting"
    project.mkdir()
    metadata = project / ".dit-folder"
    metadata.mkdir()
    (metadata / "config.json").write_text(json.dumps({"autoplay": False, "proxy": {"idle_render": False}}))
    paths = []
    for index, color in enumerate(("red", "green", "blue")):
        path = project / f"race-{index + 1}.mp4"
        subprocess.run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i", f"color=c={color}:s=320x180:r=24", "-t", "2", "-c:v", "libx264", "-pix_fmt", "yuv420p", str(path)], check=True)
        paths.append(path)
    hashes = {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in paths}
    legacy = metadata / "project.sqlite3"
    with sqlite3.connect(legacy) as db:
        db.executescript((ROOT / "src/tagging_schema.sql").read_text())
        db.execute("PRAGMA user_version=2")
        db.execute("INSERT INTO media(id,relative_path) VALUES (77,'race-1.mp4')")
        db.execute("INSERT INTO tag_rules(id,name,shortcut) VALUES (10,'Sports meeting','R')")
        db.execute("INSERT INTO tag_tree_roots VALUES(10,'C')")
        db.execute("INSERT INTO media_tag_assignments VALUES(77,10)")
        db.execute("INSERT INTO media_labels VALUES(77,'Opening race.mp4')")
        db.execute("INSERT INTO manual_dates VALUES(77,'20261114')")
        db.execute("INSERT INTO media_origins VALUES(77,'Original race')")
        db.execute("INSERT INTO directory_operations(media_id,old_path,new_path,status,error) VALUES(77,'race-1.mp4','other.mp4','failed','Existing destination')")
    before = legacy.read_bytes()
    saved = None
    for reopen in (False, True):
        host = BrowserHost(binary, directory, project)
        try:
            host.start()
            state = ready(host)["state"]
            require(state["items"][0]["mediaId"] == 77, "Legacy stable media ID changed")
            require(state["items"][0]["displayLabel"] == "Opening race.mp4", "Display label was lost")
            require(state["items"][0]["manualDate"] == "20261114", "Manual date was lost")
            if not reopen:
                dims = {}
                for name in ("Day", "Sport"):
                    current = snapshot(host)["state"]
                    response = command(host, {"type": "save_dimension", "id": None, "name": name, "order": len(current["dimensions"]), "expectedRevision": current["rulesRevision"]})
                    dims[name] = next(d["id"] for d in response["state"]["dimensions"] if d["name"] == name)
                labels = {}
                for dimension, name, key in (("Day", "Day 1", "A"), ("Day", "Day 2", "B"), ("Day", "Day 3", "C"), ("Sport", "Running", "A"), ("Sport", "Swimming", "B")):
                    response = command(host, {"type": "save_rule", "rule": {"id": 0, "tree": dims[dimension], "parent": None, "name": name, "shortcut": key, "order": 0, "ignoreShortMedia": None}})
                    labels[name] = next(r["id"] for r in response["state"]["rules"] if r["name"] == name)
                for index, day, sport in ((0, "A", "A"), (1, "B", "A"), (2, "C", "B")):
                    command(host, {"type": "select", "index": index})
                    command(host, {"type": "shortcut", "tree": dims["Day"], "key": day})
                    response = command(host, {"type": "shortcut", "tree": dims["Sport"], "key": sport})
                    require(response["state"]["items"][index]["assignments"][dims["Day"]], "Day shortcut was lost when selecting Sport")
                    require(response["state"]["selected"] == index, "Completing dimensions changed the selected media")
                    if index == 0:
                        # A repeated Sport shortcut clears its endpoint while preserving Day.
                        cleared = command(host, {"type": "shortcut", "tree": dims["Sport"], "key": sport})["state"]
                        assignments = cleared["items"][index]["assignments"]
                        require(assignments[dims["Sport"]] == [] and assignments[dims["Day"]] == [labels["Day 1"]],
                                "Repeating a scoped shortcut changed the wrong assignments")
                        restored = command(host, {"type": "apply_tag", "id": labels["Running"], "toggle": True})["state"]
                        require(restored["items"][index]["assignments"][dims["Sport"]] == [labels["Running"]],
                                "Label button did not restore the endpoint")
                # A missing dimension remains legal and survives reopening.
                command(host, {"type": "clear_tag", "tree": dims["Day"]})
                command(host, {"type": "select", "index": 0})
                saved = snapshot(host)["state"]
                # A stale dimension proposal must fail without a partial write.
                command(host, {"type": "save_dimension", "id": None, "name": "Stale", "order": 9, "expectedRevision": "stale"}, expected=400)
                require(all(d["name"] != "Stale" for d in snapshot(host)["state"]["dimensions"]), "Stale dimension was published")
            else:
                require(state["dimensions"] == saved["dimensions"], "Dimensions did not persist")
                require(state["rules"] == saved["rules"], "Rules or shortcuts did not persist")
                require([v["assignments"] for v in state["items"]] == [v["assignments"] for v in saved["items"]], "Assignments did not persist")
                require([v["mediaId"] for v in state["items"]] == [v["mediaId"] for v in saved["items"]], "Media identities changed")
            host.shutdown()
        finally:
            host.cleanup()
    require(legacy.read_bytes() == before, "Migration modified the original SQLite database")
    require(all(hashlib.sha256(p.read_bytes()).hexdigest() == hashes[p.name] for p in paths), "Source video bytes changed")
    require((metadata / "project.lbug").is_file(), "Graph database was not published")
    require(len(list((metadata / "backups").iterdir())) == 1, "Repeated open created another migration")
    print("PASS SQLite migration, scoped A shortcut and button toggles, stable selection, optional dimensions, persistent graph reopen, stable IDs, unchanged source videos")
    print(project)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, default=ROOT / "target/debug/folder")
    parser.add_argument("--directory", type=Path)
    args = parser.parse_args()
    if args.directory:
        args.directory.mkdir(parents=True, exist_ok=False)
        exercise(args.binary.resolve(), args.directory.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="folder-dimensions-") as temporary:
            exercise(args.binary.resolve(), Path(temporary))
