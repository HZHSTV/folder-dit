"""Check packaged graph dependencies without downloading or using signing keys."""
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import graph_runtime


class GraphRuntimeTests(unittest.TestCase):
    def test_windows_requires_both_libraries_and_includes_license(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            install = root / "openssl"
            (install / "bin").mkdir(parents=True)
            package = root / "package"
            package.mkdir()
            names = ("libssl-3-x64.dll", "libcrypto-3-x64.dll")
            with patch.dict(os.environ, {"OPENSSL_ROOT_DIR": str(install)}):
                with self.assertRaisesRegex(RuntimeError, "Missing graph runtime"):
                    graph_runtime.bundle_windows(package)
                for name in names:
                    (install / "bin" / name).write_bytes(name.encode())
                with self.assertRaisesRegex(RuntimeError, "license"):
                    graph_runtime.bundle_windows(package)
                (install / "LICENSE.txt").write_text("OpenSSL test license")
                graph_runtime.bundle_windows(package)
            for name in names:
                self.assertEqual((package / name).read_bytes(), name.encode())
            self.assertEqual((package / "OpenSSL-LICENSE.txt").read_text(), "OpenSSL test license")

    def test_macos_relocates_binary_and_transitive_links_without_mutating_sources(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            install = root / "openssl"
            (install / "lib").mkdir(parents=True)
            (install / "LICENSE.txt").write_text("OpenSSL test license")
            libraries = [install / "lib" / name for name in ("libssl.3.dylib", "libcrypto.3.dylib")]
            for library in libraries:
                library.write_bytes(library.name.encode())
            contents = root / "App.app/Contents"
            (contents / "MacOS").mkdir(parents=True)
            binary = contents / "MacOS/folder"
            binary.write_bytes(b"test executable")
            links = {binary: list(map(str, libraries))}
            for library in libraries:
                links[contents / "Frameworks" / library.name] = [str(library), str(libraries[1]), "/usr/lib/libSystem.B.dylib"]
            commands = []

            def execute(command, **_):
                commands.append(command)
                if command[:2] == ["install_name_tool", "-change"]:
                    target = Path(command[-1])
                    links[target] = [command[3] if link == command[2] else link for link in links[target]]

            with patch.object(graph_runtime, "linked_libraries", side_effect=lambda path: links[path]), \
                    patch.object(graph_runtime.subprocess, "run", side_effect=execute):
                graph_runtime.bundle_macos(binary, contents)
            self.assertEqual(links[binary], ["@executable_path/../Frameworks/" + p.name for p in libraries])
            for library in libraries:
                packaged = contents / "Frameworks" / library.name
                self.assertEqual(packaged.read_bytes(), library.read_bytes())
                self.assertTrue(all(link.startswith(("@loader_path/", "/usr/lib/")) for link in links[packaged]))
            self.assertEqual((contents / "Frameworks/OpenSSL-LICENSE.txt").read_text(), "OpenSSL test license")
            self.assertEqual(len([c for c in commands if c[0] == "codesign"]), 3)

    def test_macos_rejects_incomplete_or_unresolved_runtime(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for libraries in (["/usr/lib/libSystem.B.dylib"], ["@rpath/libssl.3.dylib", "@rpath/libcrypto.3.dylib"]):
                with self.subTest(libraries=libraries), patch.object(graph_runtime, "linked_libraries", return_value=libraries):
                    with self.assertRaises(RuntimeError):
                        graph_runtime.bundle_macos(root / "folder", root)


if __name__ == "__main__":
    unittest.main()
