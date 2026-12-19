#!/usr/bin/env python3
"""Run essential headless Rust regressions with bounded compilation/execution."""

import argparse
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time


# Persistence/data-loss guards, host access and stale-edit checks, plus one
# software media path. GUI and hardware matrices remain available through
# `cargo test --locked --all-features`, without compiling them in routine CI.
# libtest accepts multiple substring filters as a union, so each target runs
# only once. Video Map filters apply when that module is present in the stack.
ESSENTIAL_TESTS = [
    "project_storage::tests::",
    "tagging::graph::tests::",
    "media_identity::tests::",
    "media_tools::discovery::tests::",
    "media_tools::installer::tests::",
    "controller::media_tools::tests::",
    "ipc::tests::ipc_onboarding_",
    "file_ops::tests::publication_preserves_both_files_on_collision",
    "file_ops::tests::moves_refuse_collisions_and_remove_source_only_on_success",
    "file_ops::tests::native_hash_detects_same_size_corruption_and_cleans_only_its_output",
    "file_ops::tests::cancelled_moves_preserve_source_and_existing_destination",
    "file_ops::tests::cancellation_during_hash_readback_removes_only_owned_output",
    "file_ops::fastcopy::tests::missing_or_unlaunchable_fastcopy_uses_native_copy",
    "file_ops::fastcopy::tests::fastcopy_failures_never_publish_or_remove_the_source",
    "file_ops::fastcopy::tests::fastcopy_cannot_overwrite_a_destination_created_during_copy",
    "proxy::tests::cold_and_warm_chunks_reuse_completed_output",
    "proxy::tests::cancelling_encoder_removes_partial_outputs_and_reaps_child",
    "video_export::tests::precise_non_keyframe_range_reencodes_video_audio_and_preserves_source",
    "video_export::tests::rejects_existing_targets_source_aliases_and_invalid_ranges_without_writes",
    "video_export::tests::cancellation_before_and_during_encoding_cleans_incomplete_output",
    "browser::http::tests::",
    "browser::bridge::tests::",
    "browser::guest::tests::guest_payload_keeps_relative_media_and_error_presence_without_host_details",
    "browser::sharing::tests::only_private_interfaces_and_private_peers_are_allowed",
    "ipc::tests::ipc_protocol_rejects_unknown_fields_and_invalid_ids",
    "ipc::tests::ipc_shutdown_and_eof_deliver_json_only_and_return",
    "ipc::tests::ipc_full_output_does_not_block_shutdown_or_accumulate_replies",
    "ipc::tests::ipc_labels_are_durable_and_leave_source_unchanged",
    "ipc::tests::ipc_rules_respect_reserved_shortcuts_and_cycles",
    "ipc::tests::tag_names_at_the_utf8_limit_round_trip_and_oversized_edits_preserve_the_saved_rule",
    "ipc::tests::classification_toggles_only_matching_endpoints_and_keeps_the_selected_media",
    "ipc::tests::map_entry_and_selection_pause_without_changing_the_autoplay_preference",
    "ipc::tests::map_reclassification_validates_the_entire_branch_before_persisting_it",
    "ipc::tests::ipc_stale_",
    "ipc::tests::ipc_source_tape_seek_requires_current_revision_and_exposes_aggregate_state",
    "ipc::tests::ipc_filter_expression_validates_atomically_and_omits_absent_expression",
    "ipc::tests::map_revision_tracks_persisted_edits_and_probe_results_not_playback",
    "ipc::tests::video_map_search_returns_original_video_indices_without_changing_shared_state",
    "video_map::tests::",
]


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
                   if re.search(r"(?:^|/)folder-(?:[0-9a-f]+|(?:lib|bin)-tests)(?:\s|$)", command)]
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


def run_bounded(arguments, timeout, diagnostic_after=None, stdout=None):
    process = subprocess.Popen(arguments, start_new_session=os.name != "nt", stdout=stdout)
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


def test_executable(directory, kind):
    suffix = ".exe" if os.name == "nt" else ""
    return directory / f"folder-{kind}-tests{suffix}"


def compile_executables(command, timeout, directory):
    # Let Cargo identify exactly the two binaries from this invocation. Older
    # hashed executables may also exist in a restored target directory.
    with tempfile.TemporaryFile(mode="w+", encoding="utf-8", errors="replace") as messages:
        status = None
        try:
            status = run_bounded([*command, "--message-format=json-render-diagnostics"],
                                 timeout, stdout=messages)
        finally:
            messages.seek(0)
            if status != 0:
                # Also retain build-script output when the watchdog interrupts Cargo.
                shutil.copyfileobj(messages, sys.stderr)
        if status:
            return status
        artifacts = {}
        for line in messages:
            if not line.startswith("{"):
                continue
            message = json.loads(line)
            if message["reason"] != "compiler-artifact" or not message["profile"]["test"]:
                continue
            target = message["target"]
            if target["name"] == "folder" and target["kind"] in (["lib"], ["bin"]) and message["executable"]:
                artifacts[target["kind"][0]] = Path(message["executable"])
        if set(artifacts) != {"lib", "bin"}:
            raise RuntimeError("Cargo did not report both folder test executables")
        directory.mkdir(parents=True, exist_ok=True)
        for kind, executable in artifacts.items():
            shutil.copy2(executable, test_executable(directory, kind))
    return 0


def run_executables(directory):
    # Cargo runs the library and binary in sequence. Keep their shared deadline.
    deadline = time.monotonic() + 600
    for kind in ("lib", "bin"):
        executable = test_executable(directory, kind).resolve(strict=True)
        print(f"Running {executable.name}", flush=True)
        status = run_bounded([str(executable), "--nocapture", *ESSENTIAL_TESTS],
                             deadline - time.monotonic(), diagnostic_after=60)
        if status:
            return status
    return 0


def main(phase="all", binary_dir=None):
    # Compilation has its own deadline; test diagnostics measure execution time.
    # Keep both GUI frameworks out of test linking; Clippy checks the production
    # native app separately with default features.
    command = ["cargo", "test", "--locked", "--no-default-features", "--lib", "--bin", "folder"]
    # A cold Windows build also compiles the bundled LadybugDB C++ engine.
    # Stream build-script output so native compilation progress is visible;
    # give compilation more time without relaxing the test execution watchdog.
    windows = sys.platform == "win32"
    compile_options = ["--no-run", "-vv"] if windows else ["--no-run"]
    if phase != "test":
        timeout = 1200 if os.environ.get("LBUG_LIBRARY_DIR") else (3600 if windows else 1800)
        compile_command = [*command, *compile_options]
        compiled = (compile_executables(compile_command, timeout, binary_dir)
                    if binary_dir is not None else run_bounded(compile_command, timeout))
        if compiled or phase == "compile":
            return compiled
    if binary_dir is not None:
        return run_executables(binary_dir)
    return run_bounded(
        [*command, "--", "--nocapture", *ESSENTIAL_TESTS],
        600, diagnostic_after=60,
    )


def interrupt_program(_signal, _frame):
    raise KeyboardInterrupt


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--phase", choices=("all", "compile", "test"), default="all")
    parser.add_argument("--binary-dir", type=Path,
                        help="Stage or run the two standalone CI regression executables here")
    arguments = parser.parse_args()
    signal.signal(signal.SIGTERM, interrupt_program)
    try:
        sys.exit(main(arguments.phase, arguments.binary_dir))
    except TimeoutError as error:
        print(str(error), file=sys.stderr, flush=True)
        sys.exit(124)
    except KeyboardInterrupt:
        sys.exit(130)
