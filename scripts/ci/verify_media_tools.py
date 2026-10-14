#!/usr/bin/env python3
"""Fail CI when media tests would otherwise skip because runtime tools are missing."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def run(arguments):
    try:
        return subprocess.run(
            arguments, check=True, capture_output=True, text=True, timeout=60
        ).stdout
    except subprocess.CalledProcessError as error:
        sys.stderr.write(error.stderr or "")
        sys.stderr.flush()
        raise


def main():
    programs = {}
    for tool in ("ffmpeg", "ffprobe", "ffplay"):
        configured = os.environ.get("FOLDER_" + tool.upper(), tool)
        executable = shutil.which(configured)
        if not executable:
            raise RuntimeError("Required media tool is unavailable: " + configured)
        executable = str(Path(executable).resolve())
        programs[tool] = executable
        version = run([executable, "-version"])
        print(version.splitlines()[0], flush=True)
        if os.environ.get("GITHUB_ENV"):
            with open(os.environ["GITHUB_ENV"], "a", encoding="utf-8") as output:
                output.write("FOLDER_" + tool.upper() + "=" + executable + "\n")

    with tempfile.TemporaryDirectory(prefix="folder-ci-media-") as temporary:
        sample = str(Path(temporary) / "sample.mp4")
        run([
            programs["ffmpeg"], "-hide_banner", "-loglevel", "error", "-nostdin",
            "-f", "lavfi", "-i", "testsrc=size=160x90:rate=24",
            "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000",
            "-t", "0.25", "-c:v", "libx264", "-preset", "ultrafast",
            "-pix_fmt", "yuv420p", "-c:a", "aac", sample,
        ])
        metadata = json.loads(run([
            programs["ffprobe"], "-v", "error", "-show_entries",
            "stream=codec_name", "-of", "json", sample,
        ]))
        codecs = {stream["codec_name"] for stream in metadata["streams"]}
        if not {"h264", "aac"}.issubset(codecs):
            raise RuntimeError("FFmpeg must encode both H.264 (libx264) and AAC")
    print("Media-tool preflight passed; FFmpeg integration tests can run.")


if __name__ == "__main__":
    main()
