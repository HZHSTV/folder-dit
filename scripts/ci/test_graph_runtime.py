"""Check packaged graph dependencies without downloading or using signing keys."""
import os
import hashlib
import io
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import tarfile
import tomllib
import zipfile

import prepare_graph

import graph_runtime


class GraphRuntimeTests(unittest.TestCase):
    def test_native_library_matches_the_exact_cargo_pin(self):
        root = Path(__file__).resolve().parents[2]
        manifest = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
        lock = tomllib.loads((root / "Cargo.lock").read_text(encoding="utf-8"))
        self.assertEqual(manifest["dependencies"]["lbug"], f"={prepare_graph.VERSION}")
        self.assertEqual(
            [p["version"] for p in lock["package"] if p["name"] == "lbug"],
            [prepare_graph.VERSION],
        )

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
            self.assertEqual({p.name for p in (contents / "Frameworks").iterdir()},
                             {library.name for library in libraries})
            self.assertEqual((contents / "Resources/OpenSSL-LICENSE.txt").read_text(), "OpenSSL test license")
            self.assertEqual(len([c for c in commands if c[0] == "codesign"]), 3)

    def test_macos_rejects_incomplete_or_unresolved_runtime(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for libraries in (["/usr/lib/libSystem.B.dylib"], ["@rpath/libssl.3.dylib", "@rpath/libcrypto.3.dylib"]):
                with self.subTest(libraries=libraries), patch.object(graph_runtime, "linked_libraries", return_value=libraries):
                    with self.assertRaises(RuntimeError):
                        graph_runtime.bundle_macos(root / "folder", root)


class GraphArtifactTests(unittest.TestCase):
    def test_verified_cache_restores_native_files_without_extracting_other_paths(self):
        for platform, asset, library in [("windows", "native.zip", "lbug.lib"),
                                         ("macos", "native.tar.gz", "liblbug.a")]:
            with self.subTest(platform=platform), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                archive = root / asset
                files = {"nested/lbug.hpp": b"header", "lbug.h": b"C header", library: b"native library", "../outside": b"ignored"}
                if platform == "windows":
                    with zipfile.ZipFile(archive, "w") as output:
                        for name, data in files.items():
                            output.writestr(name, data)
                else:
                    with tarfile.open(archive, "w:gz") as output:
                        for name, data in files.items():
                            member = tarfile.TarInfo(name)
                            member.size = len(data)
                            output.addfile(member, io.BytesIO(data))
                digest = hashlib.sha256(archive.read_bytes()).hexdigest()
                archive.rename(root / f"{digest[:12]}-{asset}")
                with patch.dict(prepare_graph.ASSETS, {(platform, "arm64"): (asset, digest)}), \
                        patch.object(prepare_graph.urllib.request, "urlopen", side_effect=AssertionError("unexpected download")):
                    target = prepare_graph.prepare(platform, "arm64", root)
                    self.assertEqual({p.name for p in target.iterdir()}, {"lbug.h", "lbug.hpp", library})
                    (target / library).write_bytes(b"tampered cached library")
                    prepare_graph.prepare(platform, "arm64", root)
                    self.assertEqual((target / library).read_bytes(), b"native library")
                    self.assertEqual((target / "lbug.hpp").read_bytes(), b"header")
                    self.assertFalse((root / "outside").exists())

    def test_bad_checksum_and_incomplete_archive_fail_before_native_publication(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            archive = root / "native.zip"
            with zipfile.ZipFile(archive, "w") as output:
                output.writestr("lbug.hpp", b"header without library")
            with self.assertRaisesRegex(RuntimeError, "checksum"):
                prepare_graph.verify(archive, "0" * 64)
            digest = hashlib.sha256(archive.read_bytes()).hexdigest()
            archive.rename(root / f"{digest[:12]}-native.zip")
            with patch.dict(prepare_graph.ASSETS, {("windows", "x86_64"): ("native.zip", digest)}):
                with self.assertRaisesRegex(RuntimeError, "missing"):
                    prepare_graph.prepare("windows", "x86_64", root)
            self.assertFalse(any(root.rglob("lbug.lib")))


if __name__ == "__main__":
    unittest.main()
