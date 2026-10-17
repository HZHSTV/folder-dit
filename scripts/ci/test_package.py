"""Check that signing failures never publish a downloadable app archive."""

import contextlib
import hashlib
import io
import os
from pathlib import Path
import plistlib
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import package
import sign_macos


class PackageTests(unittest.TestCase):
    def test_windows_rejects_signing_before_reading_inputs(self):
        arguments = ["package.py", "--platform", "windows", "--arch", "x86_64",
                     "--binary", "missing", "--output", "unused", "--sign-macos"]
        with patch.object(sys, "argv", arguments), contextlib.redirect_stderr(io.StringIO()):
            with self.assertRaises(SystemExit) as result:
                package.main()
        self.assertEqual(result.exception.code, 2)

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
                    with patch.object(sys, "argv", arguments), \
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
                    contents = name + "/Folder DIT.app/Contents/"
                    info = plistlib.loads(zipped.read(contents + "Info.plist"))
                    self.assertEqual(info["CFBundleIconFile"], "app-icon.icns")
                    icon = zipped.read(contents + "Resources/app-icon.icns")
                    self.assertEqual(icon, (Path(__file__).resolve().parents[2] / "assets/app-icon.icns").read_bytes())
                checksum = archive.with_suffix(".zip.sha256").read_text(encoding="utf-8").split()[0]
                self.assertEqual(checksum, hashlib.sha256(archive.read_bytes()).hexdigest())


if __name__ == "__main__":
    unittest.main()
