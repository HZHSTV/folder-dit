#!/usr/bin/env python3
"""Check owner lifetime after abruptly terminating its isolated IPC backend."""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import tempfile
import time

from browser_smoke import BrowserHost, ROOT, require


def backend_pid(owner: int) -> int:
    if os.name == "nt":
        result = subprocess.run(
            ["powershell", "-NoProfile", "-NonInteractive", "-Command",
             f"Get-CimInstance Win32_Process -Filter 'ParentProcessId = {owner}' | "
             "Select-Object ProcessId,CommandLine | ConvertTo-Json -Compress"],
            capture_output=True, text=True, timeout=10, check=True,
        )
        rows = json.loads(result.stdout or "[]")
        rows = rows if isinstance(rows, list) else [rows]
        children = [int(row["ProcessId"]) for row in rows
                    if (row.get("CommandLine") or "").strip().endswith(" ipc")]
    else:
        result = subprocess.run(
            ["ps", "-axo", "pid=,ppid=,args="],
            capture_output=True, text=True, timeout=10, check=True,
        )
        children = []
        for line in result.stdout.splitlines():
            fields = line.strip().split(None, 2)
            if len(fields) == 3 and int(fields[1]) == owner and fields[2].endswith(" ipc"):
                children.append(int(fields[0]))
    require(len(children) == 1, "Expected exactly one IPC child of the isolated owner")
    return children[0]


def verify(host: BrowserHost, native: bool) -> None:
    host.start()
    host.initial_state()
    child = backend_pid(host.process.pid)
    # The selected PID must be the direct IPC child of this test's own process.
    # No media project is open and no normal user settings are used.
    os.kill(child, signal.SIGTERM if os.name == "nt" else signal.SIGKILL)
    if native:
        try:
            host.process.wait(timeout=20)
        except subprocess.TimeoutExpired as error:
            raise AssertionError("Native owner stayed open after its IPC backend exited") from error
        require(host.process.returncode == 0, "Native owner crashed while handling backend failure")
        try:
            with socket.create_connection(host.address, timeout=0.5):
                pass
        except OSError:
            print("PASS native owner exited and closed its listener after backend failure", flush=True)
            return
        raise AssertionError("Native owner left its listener open after backend failure")

    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        require(host.process.poll() is None, "Browser owner exited before reporting its backend error")
        status, _, body = host.request("/api/poll?after=0")
        if status == 200 and json.loads(body).get("error"):
            host.shutdown()
            print("PASS browser owner reported backend failure and accepted shutdown", flush=True)
            return
        time.sleep(0.05)
    raise AssertionError("Browser owner did not report its backend failure")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target" / "debug" / ("folder.exe" if os.name == "nt" else "folder"))
    parser.add_argument("--native", action="store_true", help="Exercise the GPUI owner on macOS/Windows")
    args = parser.parse_args()
    if args.native and sys.platform not in ("darwin", "win32"):
        parser.error("--native requires a graphical macOS/Windows session")
    with tempfile.TemporaryDirectory(prefix="folder-host-failure-") as temporary:
        host = BrowserHost(args.binary.resolve(), Path(temporary), native=args.native)
        try:
            verify(host, args.native)
        finally:
            host.cleanup()


if __name__ == "__main__":
    main()
