#!/usr/bin/env python3
"""Package already-built executables; never download or bundle FFmpeg."""

import argparse
import hashlib
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import tempfile
import zipfile


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--platform", choices=("macos", "windows"), required=True)
    parser.add_argument("--arch", choices=("arm64", "x86_64"), required=True)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument(
        "--sign-macos", action="store_true",
        help="Developer ID sign, notarize and staple the macOS app before packaging",
    )
    args = parser.parse_args()
    if args.sign_macos and args.platform != "macos":
        parser.error("--sign-macos is only valid with --platform macos")
    binary = args.binary.resolve(strict=True)
    if not binary.is_file():
        raise RuntimeError("The release executable is not a file")
    manifest = Path("Cargo.toml").read_text(encoding="utf-8")
    version = re.search(r'^version\s*=\s*"([^"]+)"', manifest, re.MULTILINE).group(1)
    name = "folder-dit-" + args.platform + "-" + args.arch
    if args.sign_macos:
        name += "-signed-notarized"
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    archive = output / (name + ".zip")
    if archive.exists():
        raise RuntimeError("Refusing to replace an existing package: " + str(archive))
    with tempfile.TemporaryDirectory(prefix="folder-ci-package-") as temporary:
        package = Path(temporary) / name
        package.mkdir()
        if args.platform == "macos":
            contents = package / "Folder DIT.app" / "Contents"
            executables = contents / "MacOS"
            executables.mkdir(parents=True)
            resources = contents / "Resources"
            resources.mkdir()
            shutil.copy2(
                Path(__file__).resolve().parents[2] / "assets" / "app-icon.icns",
                resources / "app-icon.icns",
            )
            shutil.copy2(binary, executables / "folder")
            (executables / "folder").chmod(0o755)
            launcher = executables / "launch"
            subprocess.run([
                "xcrun", "--sdk", "macosx", "clang", "-arch", args.arch,
                "-O2", "-Wall", "-Wextra", "-Werror",
                str(Path(__file__).with_name("launch_macos.c")), "-o", str(launcher),
            ], check=True)
            launcher.chmod(0o755)
            with (contents / "Info.plist").open("wb") as plist:
                plistlib.dump({
                    "CFBundleName": "Folder DIT",
                    "CFBundleDisplayName": "Folder DIT",
                    "CFBundleIdentifier": "local.folder-dit.desktop",
                    "CFBundleExecutable": "launch",
                    "CFBundlePackageType": "APPL",
                    "CFBundleIconFile": "app-icon.icns",
                    "CFBundleShortVersionString": version,
                    "CFBundleVersion": version,
                    "NSHighResolutionCapable": True,
                }, plist)
            signing_notes = (
                "This app is Developer ID signed, notarized by Apple, and stapled.\n"
                if args.sign_macos else
                "This test app is not Developer ID signed or notarized. macOS may block\n"
                "opening it until you allow this trusted build in Privacy & Security.\n"
            )
            platform_notes = (
                "Built for macOS (" + args.arch + ").\n"
                "Install media tools with Homebrew: brew install ffmpeg\n"
                "Open Folder DIT.app. Its launcher also searches the usual Homebrew paths.\n"
                + signing_notes +
                "CLI: 'Folder DIT.app/Contents/MacOS/launch' help\n"
            )
        else:
            shutil.copy2(binary, package / "folder.exe")
            platform_notes = (
                "Built and tested on Windows Server 2025 (x86_64).\n"
                "Install FFmpeg, for example with Chocolatey: choco install ffmpeg\n"
                "Ensure ffmpeg.exe, ffprobe.exe and ffplay.exe are available in PATH.\n"
                "Then open folder.exe; run 'folder.exe help' from a terminal for CLI help.\n"
                "Install Microsoft's Visual C++ 2015-2022 x64 Redistributable if the\n"
                "system reports a missing VCRUNTIME or MSVCP runtime DLL.\n"
                "This test executable is unsigned; Windows may show a reputation prompt.\n"
            )
        notes = (
            "Folder DIT " + version + " - CI test build\n\n" + platform_notes + "\n"
            "FFmpeg is a separate runtime dependency and is not included in this archive.\n"
            "Video features require ffmpeg, ffprobe and ffplay, with H.264/AAC support.\n"
            "FOLDER_FFMPEG, FOLDER_FFPROBE and FOLDER_FFPLAY can each specify a full\n"
            "executable path. No Rust toolchain or SQLite installation is required.\n"
            "See README.md and README.zh-CN.md for use, storage and preview behavior.\n\n"
            "Commit: " + os.environ.get("GITHUB_SHA", "local packaging check") + "\n"
        )
        (package / "TEST-BUILD.txt").write_text(notes, encoding="utf-8")
        for readme in ("README.md", "README.zh-CN.md"):
            shutil.copy2(readme, package / readme)
        if args.platform == "macos":
            if args.sign_macos:
                from sign_macos import sign_and_notarize
                sign_and_notarize(contents.parent)
            # Preserve executable permissions and macOS bundle metadata in the ZIP.
            subprocess.run([
                "ditto", "-c", "-k", "--sequesterRsrc", "--keepParent",
                str(package), str(archive),
            ], check=True)
        else:
            with zipfile.ZipFile(archive, "x", zipfile.ZIP_DEFLATED) as bundle:
                for source in sorted(package.rglob("*")):
                    if source.is_file():
                        bundle.write(source, source.relative_to(package.parent))
    digest = hashlib.sha256()
    with archive.open("rb") as contents:
        for chunk in iter(lambda: contents.read(1024 * 1024), b""):
            digest.update(chunk)
    archive.with_suffix(".zip.sha256").write_text(
        digest.hexdigest() + "  " + archive.name + "\n", encoding="utf-8"
    )
    print(archive)


if __name__ == "__main__":
    main()
