"""Run the Windows installer offline, with fixture tools and blocked installers."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


INSTALLER = Path(__file__).resolve().parents[1] / "install-ffmpeg.ps1"
POWERSHELL = shutil.which("powershell.exe") if os.name == "nt" else None


@unittest.skipUnless(POWERSHELL, "Windows PowerShell is required for executable fixtures")
class InstallFFmpegWindowsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temporary = tempfile.TemporaryDirectory(prefix="folder-tool-executable-")
        cls.addClassCleanup(temporary.cleanup)
        root = Path(temporary.name)
        cls.executable = root / "fixture.exe"
        compiler = root / "compile.ps1"
        compiler.write_text(
            """param([string]$OutputPath)
$ErrorActionPreference = 'Stop'
Add-Type -OutputAssembly $OutputPath -OutputType ConsoleApplication -TypeDefinition @'
public static class FixtureTool {
    public static int Main(string[] args) {
        if (args.Length != 1 || args[0] != "-version") return 2;
        string name = System.IO.Path.GetFileNameWithoutExtension(
            System.Reflection.Assembly.GetExecutingAssembly().Location);
        System.Console.WriteLine(name + " version fixture");
        return 0;
    }
}
'@
""",
            encoding="utf-8",
        )
        result = subprocess.run(
            [POWERSHELL, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
             "-File", str(compiler), "-OutputPath", str(cls.executable)],
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )
        if result.returncode:
            raise RuntimeError(f"Could not compile local tool fixture: {result.stderr}")

    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="folder-windows-installer-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        # Build the Unicode path in Python; never embed it in an ANSI-read PS1.
        self.tools = self.root / "media \u5a92\u4f53 tools \u00e9"
        self.tools.mkdir()
        for tool in ("ffmpeg", "ffprobe", "ffplay"):
            shutil.copyfile(self.executable, self.tools / f"{tool}.exe")
        self.commands = self.root / "empty-path"
        self.commands.mkdir()
        self.config = self.root / "settings" / "media-tools.json"
        self.config.parent.mkdir()
        self.install_root = self.root / "portable-installs"
        self.installer_calls = self.root / "installer-calls"
        self.runner = self.root / "run.ps1"
        self.runner.write_text(
            """param([string]$Installer, [string]$ConfigPath, [string]$InstallRoot, [switch]$DirectDownload)
$ErrorActionPreference = 'Stop'
function Block-Installer([string]$Name) {
    [IO.File]::AppendAllText($env:FOLDER_INSTALLER_GUARD, $Name + "`n")
    throw "Unexpected installer or network call: $Name"
}
function global:winget.exe { Block-Installer 'winget' }
function global:scoop { Block-Installer 'scoop' }
function global:choco.exe { Block-Installer 'choco' }
function global:curl.exe { Block-Installer 'curl' }
function global:Invoke-WebRequest { Block-Installer 'Invoke-WebRequest' }
& $Installer -ConfigPath $ConfigPath -InstallRoot $InstallRoot -DirectDownload:$DirectDownload
""",
            encoding="utf-8",
        )
        self.env = os.environ.copy()
        self.env["PATH"] = str(self.commands)
        self.env["LOCALAPPDATA"] = str(self.root / "local-app-data")
        self.env["FOLDER_INSTALLER_GUARD"] = str(self.installer_calls)

    def save_directory(self, directory):
        original = json.dumps(
            {"version": 1, "directory": str(directory)}, ensure_ascii=False
        ).encode("utf-8") + b"\n"
        self.config.write_bytes(original)
        return original

    def run_installer(self, direct_download=False):
        command = [
            POWERSHELL, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
            "-File", str(self.runner), "-Installer", str(INSTALLER),
            "-ConfigPath", str(self.config), "-InstallRoot", str(self.install_root),
        ]
        if direct_download:
            command.append("-DirectDownload")
        return subprocess.run(
            command, cwd=self.root, env=self.env, capture_output=True,
            text=True, timeout=30, check=False,
        )

    def test_saved_utf8_portable_directory_is_reused_even_with_direct_download(self):
        original = self.save_directory(self.tools)
        self.assertFalse(original.startswith(b"\xef\xbb\xbf"))
        self.assertIn("\u5a92\u4f53".encode("utf-8"), original)
        for direct in (False, True):
            with self.subTest(direct_download=direct):
                result = self.run_installer(direct)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(self.config.read_bytes(), original)
                self.assertEqual(list(self.config.parent.iterdir()), [self.config])
                self.assertFalse(self.install_root.exists())
                self.assertFalse(self.installer_calls.exists())

    def test_invalid_config_is_preserved_before_installation_or_download(self):
        for original in (b"invalid json", b'{"version":1,"directory":"relative"}'):
            for direct in (False, True):
                with self.subTest(original=original, direct_download=direct):
                    self.config.write_bytes(original)
                    result = self.run_installer(direct)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertEqual(self.config.read_bytes(), original)
                    self.assertEqual(list(self.config.parent.iterdir()), [self.config])
                    self.assertFalse(self.install_root.exists())
                    self.assertFalse(self.installer_calls.exists())

    def test_incomplete_saved_tools_fall_through_to_existing_path_tools(self):
        broken = self.root / "incomplete tools"
        broken.mkdir()
        shutil.copyfile(self.executable, broken / "ffmpeg.exe")
        self.env["PATH"] = str(self.tools)
        for direct in (False, True):
            with self.subTest(direct_download=direct):
                self.save_directory(broken)
                result = self.run_installer(direct)
                self.assertEqual(result.returncode, 0, result.stderr)
                saved = json.loads(self.config.read_text(encoding="utf-8-sig"))
                self.assertEqual(Path(saved["directory"]), self.tools)
                self.assertFalse(self.install_root.exists())
                self.assertFalse(self.installer_calls.exists())


if __name__ == "__main__":
    unittest.main()
