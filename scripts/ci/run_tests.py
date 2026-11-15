#!/usr/bin/env python3
"""Run every Rust test, retaining diagnostics for stalled macOS media workers."""

import argparse
import os
import re
import signal
import subprocess
import sys
import time


def descendants(snapshot, parent):
    """Select only the test command's descendants, never unrelated runner jobs."""
    rows = []
    for line in snapshot.splitlines():
        fields = line.strip().split(None, 2)
        if len(fields) == 3 and fields[0].isdigit() and fields[1].isdigit():
            rows.append((int(fields[0]), int(fields[1]), fields[2]))
    selected = {parent}
    while True:
        found = {pid for pid, ppid, _ in rows if ppid in selected}
        if found <= selected:
            break
        selected.update(found)
    return [row for row in rows if row[0] in selected]


def diagnose_macos(parent):
    print("Tests are still running after 60 seconds; collecting macOS diagnostics.", flush=True)
    try:
        snapshot = subprocess.run(
            ["ps", "-axo", "pid=,ppid=,command="], check=True,
            capture_output=True, text=True, timeout=10,
        ).stdout
        processes = descendants(snapshot, parent)
        # No environment values are requested. Print only this Cargo process
        # tree, including FFmpeg arguments needed to identify the stalled stage.
        for pid, ppid, command in processes:
            print(f"pid={pid} parent={ppid} {command}", flush=True)
        targets = [pid for pid, _, command in processes
                   if re.search(r"(?:^|/)folder-[0-9a-f]+(?:\s|$)", command)]
        for pid in targets[:4]:
            print(f"Sampling Rust test process {pid}", flush=True)
            sample = subprocess.run(
                ["sample", str(pid), "2", "1"], capture_output=True,
                text=True, timeout=15,
            )
            print(sample.stdout, flush=True)
            print(sample.stderr, file=sys.stderr, flush=True)
    except (OSError, subprocess.SubprocessError) as error:
        print(f"Optional stall diagnostics could not finish: {type(error).__name__}", flush=True)


def terminate_tree(process):
    if os.name == "nt":
        # taskkill /T includes FFmpeg grandchildren, unlike Popen.kill alone.
        subprocess.run(
            ["taskkill", "/PID", str(process.pid), "/T", "/F"],
            capture_output=True, timeout=15, check=False,
        )
    else:
        try:
            os.killpg(process.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            pass
        # Cargo may exit before a descendant does. Kill the remaining group
        # even when wait() already returned, so no media worker is left behind.
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    try:
        process.wait(timeout=5)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait(timeout=5)


def run_bounded(arguments, timeout, diagnostic_after=None):
    process = subprocess.Popen(arguments, start_new_session=os.name != "nt")
    started = time.monotonic()
    diagnosed = False
    try:
        while True:
            elapsed = time.monotonic() - started
            if elapsed >= timeout:
                raise TimeoutError(f"Command exceeded {timeout} seconds: {' '.join(arguments)}")
            if (not diagnosed and diagnostic_after is not None
                    and elapsed >= diagnostic_after and sys.platform == "darwin"):
                diagnosed = True
                diagnose_macos(process.pid)
            try:
                return process.wait(timeout=min(1, max(0.01, timeout - elapsed)))
            except subprocess.TimeoutExpired:
                pass
    except BaseException:
        terminate_tree(process)
        raise


def main(all_features=False):
    # Compilation has its own deadline; test diagnostics measure execution time.
    command = ["cargo", "test", "--locked"]
    if all_features:
        command.append("--all-features")
    # A cold Windows build also compiles the bundled LadybugDB C++ engine.
    # Stream build-script output so native compilation progress is visible;
    # give compilation more time without relaxing the test execution watchdog.
    windows = sys.platform == "win32"
    compile_options = ["--no-run", "-vv"] if windows else ["--no-run"]
    compiled = run_bounded([*command, *compile_options], 3600 if windows else 1800)
    if compiled:
        return compiled
    return run_bounded(
        [*command, "--", "--nocapture"],
        600, diagnostic_after=60,
    )


def interrupt_program(_signal, _frame):
    raise KeyboardInterrupt


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--all-features", action="store_true")
    arguments = parser.parse_args()
    signal.signal(signal.SIGTERM, interrupt_program)
    try:
        sys.exit(main(arguments.all_features))
    except TimeoutError as error:
        print(str(error), file=sys.stderr, flush=True)
        sys.exit(124)
    except KeyboardInterrupt:
        sys.exit(130)
