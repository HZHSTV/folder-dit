"""Exercise the shell installer with local tool fixtures and isolated settings."""

import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile
import unittest


INSTALLER = Path(__file__).resolve().parents[1] / "install-ffmpeg.sh"


@unittest.skipUnless(os.name == "posix", "The shell installer targets macOS")
class InstallFFmpegTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="folder-installer-test-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.tools = self.root / "tools with spaces"
        self.tools.mkdir()
        self.commands = self.root / "commands"
        self.commands.mkdir()
        self.config = self.root / "settings" / "media-tools.json"
        self.installer_calls = self.root / "installer-calls"
        self.bash = shutil.which("bash")
        self.assertIsNotNone(self.bash)
        for tool in ("ffmpeg", "ffprobe", "ffplay"):
            self.write_executable(
                self.tools / tool,
                f'[ "$1" = -version ] || exit 2\nprintf "%s\\n" "{tool} version fixture"\n',
            )
        self.write_executable(
            self.commands / "python3",
            f'exec {shlex.quote(sys.executable)} "$@"\n',
        )
        dirname = shutil.which("dirname")
        self.assertIsNotNone(dirname)
        (self.commands / "dirname").symlink_to(dirname)
        # A fixture failure must never trigger a real installation or download.
        for command in ("brew", "port", "sudo", "curl"):
            self.write_executable(
                self.commands / command,
                f'printf "%s\\n" {shlex.quote(command)} >> {shlex.quote(str(self.installer_calls))}\n'
                f'printf "%s\\n" "Unexpected installer command: {command}" >&2\nexit 97\n',
            )
        self.env = os.environ.copy()
        self.env.pop("BASH_ENV", None)
        self.env["FOLDER_MEDIA_TOOLS_CONFIG"] = str(self.config)
        self.env["PATH"] = f"{self.tools.name}:{self.commands}"
        # CDPATH must not redirect normalization or add output to the saved path.
        self.env["CDPATH"] = str(self.root / "elsewhere")
        (self.root / "elsewhere" / self.tools.name).mkdir(parents=True)

    @staticmethod
    def write_executable(path, body):
        path.write_text("#!/bin/sh\n" + body, encoding="utf-8")
        path.chmod(0o755)

    def run_installer(self, cwd=None):
        return subprocess.run(
            [self.bash, str(INSTALLER)],
            cwd=cwd or self.root,
            env=self.env,
            capture_output=True,
            text=True,
            timeout=15,
            check=False,
        )

    def test_relative_path_saves_absolute_directory_and_allows_rerun(self):
        for entry in (self.tools.name, f"./{self.tools.name}", str(self.tools)):
            with self.subTest(path_entry=entry):
                self.config.unlink(missing_ok=True)
                self.env["PATH"] = f"{entry}:{self.commands}"
                result = self.run_installer()
                self.assertEqual(result.returncode, 0, result.stderr)
                saved = json.loads(self.config.read_text(encoding="utf-8"))
                self.assertEqual(set(saved), {"version", "directory"})
                self.assertEqual(saved["version"], 1)
                self.assertTrue(Path(saved["directory"]).is_absolute())
                self.assertEqual(Path(saved["directory"]), self.tools)
                # The app can launch the saved tools from an unrelated directory.
                for tool in ("ffmpeg", "ffprobe", "ffplay"):
                    version = subprocess.run(
                        [str(Path(saved["directory"]) / tool), "-version"],
                        cwd=self.root / "elsewhere",
                        capture_output=True,
                        text=True,
                        timeout=5,
                        check=True,
                    )
                    self.assertTrue(version.stdout.startswith(f"{tool} version"))
                self.assertEqual(self.run_installer().returncode, 0)
        self.assertFalse(self.installer_calls.exists())

    def test_saved_installation_is_reused_without_path_or_installer_calls(self):
        stable = self.root / "saved stable tools"
        stable.symlink_to(self.tools, target_is_directory=True)
        self.config.parent.mkdir()
        original = json.dumps({"version": 1, "directory": str(stable)}).encode() + b"\n"
        self.config.write_bytes(original)
        self.env["PATH"] = str(self.commands)
        for _ in range(2):
            result = self.run_installer(cwd=self.root / "elsewhere")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(self.config.read_bytes(), original)
            self.assertFalse(self.installer_calls.exists())
            self.assertEqual(list(self.config.parent.iterdir()), [self.config])

    def test_broken_saved_tools_fall_through_to_valid_path_installation(self):
        broken = self.root / "broken tools"
        broken.mkdir()
        self.write_executable(broken / "ffmpeg", "exit 3\n")
        self.config.parent.mkdir()
        self.config.write_text(json.dumps({"version": 1, "directory": str(broken)}))
        result = self.run_installer()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(self.config.read_text())["directory"], str(self.tools))
        self.assertFalse(self.installer_calls.exists())

    def test_preserves_stable_installation_symlink(self):
        stable = self.root / "stable-tools"
        stable.symlink_to(self.tools, target_is_directory=True)
        self.env["PATH"] = f"{stable.name}:{self.commands}"
        result = self.run_installer()
        self.assertEqual(result.returncode, 0, result.stderr)
        saved = json.loads(self.config.read_text(encoding="utf-8"))
        self.assertEqual(saved["directory"], str(stable))

    def test_invalid_existing_config_is_preserved(self):
        self.config.parent.mkdir()
        self.env["PATH"] = str(self.commands)
        for original in (b'{"version":1,"directory":"relative-existing-path"}\n', b"invalid json"):
            with self.subTest(original=original):
                self.config.write_bytes(original)
                result = self.run_installer()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("Invalid existing config; preserved", result.stderr)
                self.assertEqual(self.config.read_bytes(), original)
                self.assertEqual(list(self.config.parent.iterdir()), [self.config])
                self.assertFalse(self.installer_calls.exists())

    def test_existing_config_without_python_stops_before_mutation(self):
        (self.commands / "python3").unlink()
        self.config.parent.mkdir()
        original = json.dumps({"version": 1, "directory": str(self.tools)}).encode()
        self.config.write_bytes(original)
        self.env["PATH"] = str(self.commands)
        result = self.run_installer()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Cannot validate existing config without Python 3", result.stderr)
        self.assertEqual(self.config.read_bytes(), original)
        self.assertFalse(self.installer_calls.exists())
        self.assertEqual(list(self.config.parent.iterdir()), [self.config])

    def test_without_python_manual_selection_uses_absolute_path(self):
        (self.commands / "python3").unlink()
        result = self.run_installer()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"select this executable: {self.tools}/ffmpeg", result.stdout)
        self.assertFalse(self.config.exists())


if __name__ == "__main__":
    unittest.main()
