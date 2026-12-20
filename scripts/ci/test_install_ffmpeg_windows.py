"""Run the Windows installer offline, with fixture tools and blocked installers."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


INSTALLER = Path(__file__).resolve().parents[1] / "install-ffmpeg.ps1"
# Use the runner's native PowerShell 7 on Windows on Arm. Keep Windows
# PowerShell 5.1 coverage on x64, including the emulated-Arm fixtures.
SHELL_NAME = "pwsh.exe" if os.environ.get("RUNNER_ARCH") == "ARM64" else "powershell.exe"
POWERSHELL = shutil.which(SHELL_NAME) if os.name == "nt" else None


@unittest.skipUnless(os.name == "nt", "Windows is required for executable fixtures")
class InstallFFmpegWindowsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if not POWERSHELL:
            raise RuntimeError(f"Installer tests require {SHELL_NAME} on PATH")
        print(f"Running Windows installer fixtures with {POWERSHELL}", flush=True)
        temporary = tempfile.TemporaryDirectory(prefix="folder-tool-executable-")
        cls.addClassCleanup(temporary.cleanup)
        root = Path(temporary.name)
        cls.executable = root / "fixture.exe"
        # Invoke the in-box compiler directly. PowerShell 5.1's nested Add-Type
        # compilation can hang on Windows on Arm before any installer test runs.
        framework = Path(os.environ["SystemRoot"]) / "Microsoft.NET"
        compiler = framework / "Framework" / "v4.0.30319" / "csc.exe"
        if not compiler.is_file():
            compiler = framework / "Framework64" / "v4.0.30319" / "csc.exe"
        source = root / "fixture.cs"
        source.write_text(
            """public static class FixtureTool {
    public static int Main(string[] args) {
        if (args.Length != 1 || args[0] != "-version") return 2;
        string name = System.IO.Path.GetFileNameWithoutExtension(
            System.Reflection.Assembly.GetExecutingAssembly().Location);
        System.Console.WriteLine(name + " version fixture");
        return 0;
    }
}
""",
            encoding="utf-8",
        )
        result = subprocess.run(
            [str(compiler), "/nologo", "/target:exe", "/platform:anycpu",
             f"/out:{cls.executable}", str(source)],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )
        if result.returncode:
            raise RuntimeError(f"Could not compile local tool fixture: {result.stdout}{result.stderr}")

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
function global:Get-CimInstance {
    [PSCustomObject]@{ Architecture = [int]$env:FIXTURE_CPU }
}
function global:winget.exe {
    if (-not $env:FIXTURE_WINGET_TOOLS) { Block-Installer 'winget' }
    [IO.File]::AppendAllText($env:FOLDER_INSTALLER_GUARD, ($args -join ' ') + "`n")
    $packages = Join-Path $env:LOCALAPPDATA 'Microsoft\\WinGet\\Packages'
    $bin = Join-Path $packages ($args[2] + '_fixture\\build\\bin')
    New-Item -ItemType Directory -Path $bin -Force | Out-Null
    Get-ChildItem -LiteralPath $env:FIXTURE_WINGET_TOOLS -File | Copy-Item -Destination $bin
}
function global:scoop { Block-Installer 'scoop' }
function global:choco.exe { Block-Installer 'choco' }
function global:curl.exe { Block-Installer 'curl' }
function global:Invoke-WebRequest { Block-Installer 'Invoke-WebRequest' }
if ($env:FIXTURE_PROCESS) {
    $env:PROCESSOR_ARCHITECTURE = $env:FIXTURE_PROCESS
    $env:PROCESSOR_ARCHITEW6432 = $null
}
& $Installer -ConfigPath $ConfigPath -InstallRoot $InstallRoot -DirectDownload:$DirectDownload
""",
            encoding="utf-8",
        )
        self.env = os.environ.copy()
        self.env["PATH"] = str(self.commands)
        self.env["LOCALAPPDATA"] = str(self.root / "local-app-data")
        self.env["FOLDER_INSTALLER_GUARD"] = str(self.installer_calls)
        self.env.pop("FIXTURE_WINGET_TOOLS", None)
        self.env.pop("FIXTURE_PROCESS", None)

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
            command, cwd=self.root, env=self.env, stdin=subprocess.DEVNULL,
            capture_output=True, text=True, timeout=60, check=False,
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

    def check_winget(self, process, cpu, package, arch_args):
        self.env.update(FIXTURE_PROCESS=process, FIXTURE_CPU=cpu, FIXTURE_WINGET_TOOLS=str(self.tools))
        result = self.run_installer()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            self.installer_calls.read_text(encoding="utf-8").splitlines(),
            [f"install --id {package} --exact --source winget{arch_args} "
             "--accept-source-agreements --accept-package-agreements --disable-interactivity"],
        )
        expected = (Path(self.env["LOCALAPPDATA"]) / "Microsoft" / "WinGet" / "Packages"
                    / f"{package}_fixture" / "build" / "bin")
        saved = json.loads(self.config.read_text(encoding="utf-8-sig"))
        # Windows can give Python an 8.3 TEMP path while PowerShell expands
        # the same directory to its long name when enumerating packages.
        self.assertTrue(expected.samefile(saved["directory"]), saved["directory"])
        self.assertFalse(self.install_root.exists())

    def test_native_arm64_uses_native_winget_tools(self):
        self.check_winget("ARM64", "12", "BtbN.FFmpeg.GPL", " --architecture arm64")

    def test_emulated_x64_shell_uses_native_arm64_tools(self):
        self.check_winget("AMD64", "12", "BtbN.FFmpeg.GPL", " --architecture arm64")

    def test_native_x64_keeps_existing_winget_package(self):
        self.check_winget("AMD64", "9", "Gyan.FFmpeg", "")

    def test_direct_arm64_download_discloses_emulation_before_downloading(self):
        self.env.update(FIXTURE_PROCESS="ARM64", FIXTURE_CPU="12")
        result = self.run_installer(direct_download=True)
        self.assertNotEqual(result.returncode, 0)  # The fixture blocks all downloads.
        self.assertIn("x64 emulation", result.stdout)
        self.assertEqual(self.installer_calls.read_text(encoding="utf-8").splitlines(), ["curl"])
        self.assertFalse(self.config.exists())


if __name__ == "__main__":
    unittest.main()
