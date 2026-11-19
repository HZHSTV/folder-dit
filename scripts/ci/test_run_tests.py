"""Check the CI watchdog without launching Cargo or real signing/media jobs."""

from contextlib import redirect_stderr
from io import StringIO
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import Mock, patch

import run_tests


class RunnerTests(unittest.TestCase):
    def test_failed_or_interrupted_compile_replays_captured_output(self):
        for result in (101, TimeoutError("compile exceeded deadline")):
            def failed_compile(command, timeout, stdout):
                stdout.write("native build diagnostic\n")
                if isinstance(result, TimeoutError):
                    raise result
                return result

            with self.subTest(result=result), redirect_stderr(StringIO()) as errors, \
                    patch.object(run_tests, "run_bounded", side_effect=failed_compile):
                if isinstance(result, TimeoutError):
                    with self.assertRaises(TimeoutError):
                        run_tests.compile_executables(["cargo"], 20, Path("."))
                else:
                    self.assertEqual(run_tests.compile_executables(["cargo"], 20, Path(".")), 101)
                self.assertIn("native build diagnostic", errors.getvalue())

    def test_standalone_executables_share_the_watchdog_and_report_failure(self):
        with tempfile.TemporaryDirectory() as directory:
            binaries = Path(directory)
            for kind in ("lib", "bin"):
                run_tests.test_executable(binaries, kind).touch()
            with patch.object(run_tests.time, "monotonic", side_effect=[0, 1, 5]), \
                    patch.object(run_tests, "run_bounded", side_effect=[0, 7]) as run:
                self.assertEqual(run_tests.main("test", binaries), 7)
                self.assertEqual([call.args[1] for call in run.call_args_list], [599, 595])
                for call in run.call_args_list:
                    self.assertEqual(call.args[0][1:], ["--nocapture", *run_tests.ESSENTIAL_TESTS])
                    self.assertEqual(call.kwargs["diagnostic_after"], 60)

    def test_process_selection_excludes_unrelated_jobs(self):
        snapshot = "10 1 cargo test\n11 10 target/debug/deps/folder-abc\n12 11 ffmpeg -i source.mp4\n13 1 unrelated\n14 12 worker\n"
        self.assertEqual([row[0] for row in run_tests.descendants(snapshot, 10)], [10, 11, 12, 14])

    def test_success_and_failure_exit_codes_are_preserved(self):
        process = Mock(pid=10)
        process.wait.return_value = 7
        with patch.object(run_tests.subprocess, "Popen", return_value=process), \
                patch.object(run_tests, "terminate_tree") as cleanup:
            self.assertEqual(run_tests.run_bounded(["test"], 10), 7)
            cleanup.assert_not_called()

    def test_diagnostic_runs_once_only_on_macos(self):
        for platform, expected in [("darwin", 1), ("win32", 0)]:
            with self.subTest(platform=platform):
                process = Mock(pid=10)
                process.wait.side_effect = [subprocess.TimeoutExpired("test", 1), 0]
                with patch.object(run_tests.subprocess, "Popen", return_value=process), \
                        patch.object(run_tests.time, "monotonic", side_effect=[0, 61, 62]), \
                        patch.object(run_tests.sys, "platform", platform), \
                        patch.object(run_tests, "diagnose_macos") as diagnostics:
                    self.assertEqual(run_tests.run_bounded(["test"], 600, 60), 0)
                    self.assertEqual(diagnostics.call_count, expected)

    def test_timeout_and_interrupt_clean_process_tree(self):
        process = Mock(pid=10)
        with patch.object(run_tests.subprocess, "Popen", return_value=process), \
                patch.object(run_tests.time, "monotonic", side_effect=[0, 601]), \
                patch.object(run_tests, "terminate_tree") as cleanup:
            with self.assertRaises(TimeoutError):
                run_tests.run_bounded(["test"], 600)
            cleanup.assert_called_once_with(process)
        process.wait.side_effect = KeyboardInterrupt
        with patch.object(run_tests.subprocess, "Popen", return_value=process), \
                patch.object(run_tests, "terminate_tree") as cleanup:
            with self.assertRaises(KeyboardInterrupt):
                run_tests.run_bounded(["test"], 600)
            cleanup.assert_called_once_with(process)

    def test_posix_cleanup_kills_group_even_after_cargo_exits(self):
        process = Mock(pid=10)
        process.wait.return_value = 0
        with patch.object(run_tests.os, "name", "posix"), \
                patch.object(run_tests.signal, "SIGKILL", 9, create=True), \
                patch.object(run_tests.os, "killpg", create=True) as kill:
            run_tests.terminate_tree(process)
            self.assertEqual(kill.call_args_list[0].args, (10, run_tests.signal.SIGTERM))
            self.assertEqual(kill.call_args_list[1].args, (10, run_tests.signal.SIGKILL))

    def test_windows_cleanup_targets_descendants(self):
        process = Mock(pid=10)
        with patch.object(run_tests.os, "name", "nt"), \
                patch.object(run_tests.subprocess, "run") as execute:
            run_tests.terminate_tree(process)
            self.assertEqual(execute.call_args.args[0], ["taskkill", "/PID", "10", "/T", "/F"])
            process.wait.assert_called_once_with(timeout=5)

    def test_compile_failure_does_not_start_tests(self):
        for platform in ("darwin", "win32"):
            with self.subTest(platform=platform), \
                    patch.object(run_tests.sys, "platform", platform), \
                    patch.object(run_tests, "run_bounded", return_value=2) as execute:
                self.assertEqual(run_tests.main(), 2)
                options = ["--no-run", "-vv"] if platform == "win32" else ["--no-run"]
                execute.assert_called_once_with(
                    ["cargo", "test", "--locked", "--no-default-features", "--lib", "--bin", "folder", *options],
                    3600 if platform == "win32" else 1800,
                )

    def test_essential_tests_run_once_with_captured_failures_visible(self):
        for platform in ("darwin", "win32"):
            with self.subTest(platform=platform), \
                    patch.object(run_tests.sys, "platform", platform), \
                    patch.object(run_tests, "run_bounded", side_effect=[0, 0]) as execute:
                self.assertEqual(run_tests.main(), 0)
                command = ["cargo", "test", "--locked", "--no-default-features", "--lib", "--bin", "folder"]
                options = ["--no-run", "-vv"] if platform == "win32" else ["--no-run"]
                self.assertEqual(execute.call_args_list[0].args,
                                 ([*command, *options], 3600 if platform == "win32" else 1800))
                self.assertEqual(execute.call_args.args,
                                 ([*command, "--", "--nocapture", *run_tests.ESSENTIAL_TESTS], 600))
                self.assertEqual(execute.call_args.kwargs, {"diagnostic_after": 60})
        for phase, expected_command in (("compile", "--no-run"), ("test", "--nocapture")):
            with self.subTest(phase=phase), patch.dict(run_tests.os.environ, {"LBUG_LIBRARY_DIR": "verified"}), \
                    patch.object(run_tests, "run_bounded", return_value=0) as execute:
                self.assertEqual(run_tests.main(phase), 0)
                self.assertEqual(execute.call_count, 1)
                self.assertIn(expected_command, execute.call_args.args[0])
                self.assertEqual(execute.call_args.args[1], 1200 if phase == "compile" else 600)


if __name__ == "__main__":
    unittest.main()
