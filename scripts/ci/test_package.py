"""Check desktop archives and reject failures before publication."""

import contextlib
import hashlib
import io
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import package
import sign_macos


class PackageTests(unittest.TestCase):
    def test_rejects_incompatible_flags_before_reading_inputs(self):
        for platform, option in (("windows", "--sign-macos"), ("macos", "--test-windows")):
            arguments = ["package.py", "--platform", platform, "--arch", "arm64",
                         "--binary", "missing", "--output", "unused", option]
            with self.subTest(platform=platform), patch.object(sys, "argv", arguments), \
                    contextlib.redirect_stderr(io.StringIO()):
                with self.assertRaises(SystemExit) as result:
                    package.main()
                self.assertEqual(result.exception.code, 2)

    def test_windows_packages_match_target_and_require_successful_smoke_when_requested(self):
        for arch, runtime in (("arm64", "ARM64"), ("x86_64", "x64")):
            with self.subTest(arch=arch), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary).resolve()
                binary = root / "folder.exe"
                binary.write_bytes(b"test executable")
                output = root / "artifacts"
                arguments = ["package.py", "--platform", "windows", "--arch", arch,
                             "--binary", str(binary), "--output", str(output), "--test-windows"]
                name = f"folder-dit-windows-{arch}"
                with contextlib.chdir(Path(__file__).resolve().parents[2]), \
                        patch.object(sys, "argv", arguments), patch.object(package, "bundle_windows") as bundle, \
                        patch.dict(os.environ, {"SYSTEMROOT": str(root)}), \
                        patch.object(package.subprocess, "run") as execute:
                    execute.return_value.stdout = b""
                    with self.assertRaisesRegex(RuntimeError, "failed to display CLI help"):
                        package.main()
                    self.assertEqual(list(output.iterdir()), [])
                    execute.return_value.stdout = b"Folder DIT\n"
                    package.main()
                    staged, target = bundle.call_args.args
                    self.assertEqual(target, arch)
                    self.assertEqual(staged.name, name)
                    self.assertEqual(execute.call_args.args[0], [str(staged / "folder.exe"), "help"])
                    self.assertEqual(execute.call_args.kwargs["cwd"], staged)
                    self.assertEqual(execute.call_args.kwargs["env"]["PATH"], str(root / "System32"))
                    self.assertTrue(execute.call_args.kwargs["check"])
                archive = output / (name + ".zip")
                with zipfile.ZipFile(archive) as zipped:
                    notes = zipped.read(name + "/TEST-BUILD.txt").decode()
                    self.assertIn(f"Windows ({arch})", notes)
                    self.assertIn(f"{runtime} Redistributable", notes)
                    self.assertEqual(zipped.read(name + "/folder.exe"), binary.read_bytes())
                checksum = archive.with_suffix(".zip.sha256").read_text(encoding="utf-8").split()[0]
                self.assertEqual(checksum, hashlib.sha256(archive.read_bytes()).hexdigest())

    @unittest.skipUnless(sys.platform == "darwin", "Native macOS packaging uses clang and ditto")
    def test_final_archive_includes_only_successful_signing_result(self):
        for accepted in (False, True):
            with self.subTest(accepted=accepted), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary).resolve()
                binary = root / "folder"
                binary.write_bytes(b"test executable")
                (root / "Cargo.toml").write_text('version = "0.1.0"\n', encoding="utf-8")
                for name in ("README.md", "README.zh-CN.md"):
                    (root / name).write_text("test docs\n", encoding="utf-8")
                output = root / "artifacts"
                arguments = ["package.py", "--platform", "macos", "--arch", "arm64",
                             "--binary", str(binary), "--output", str(output), "--sign-macos"]

                def signer(app):
                    self.assertEqual(list(output.iterdir()), [])
                    launcher = app / "Contents/MacOS/launch"
                    self.assertEqual(launcher.read_bytes()[:4], bytes.fromhex("cffaedfe"))
                    if not accepted:
                        raise RuntimeError("mock notarization rejected")
                    (app / "mock-stapled-ticket").write_bytes(b"test ticket")

                previous = Path.cwd()
                try:
                    os.chdir(root)
                    with patch.object(package, "bundle_macos"), patch.object(sys, "argv", arguments), \
                            patch.object(sign_macos, "sign_and_notarize", side_effect=signer):
                        if accepted:
                            package.main()
                        else:
                            with self.assertRaisesRegex(RuntimeError, "mock notarization rejected"):
                                package.main()
                finally:
                    os.chdir(previous)
                self.assertEqual(binary.read_bytes(), b"test executable")
                if not accepted:
                    self.assertEqual(list(output.iterdir()), [])
                    continue
                name = "folder-dit-macos-arm64-signed-notarized"
                archive = output / (name + ".zip")
                with zipfile.ZipFile(archive) as zipped:
                    self.assertEqual(zipped.read(name + "/Folder DIT.app/mock-stapled-ticket"), b"test ticket")
                checksum = archive.with_suffix(".zip.sha256").read_text(encoding="utf-8").split()[0]
                self.assertEqual(checksum, hashlib.sha256(archive.read_bytes()).hexdigest())


if __name__ == "__main__":
    unittest.main()
