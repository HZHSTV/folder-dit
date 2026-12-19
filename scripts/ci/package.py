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
from graph_runtime import bundle_macos, bundle_windows


def smoke_windows(package):
    # Exercise the staged runtime without the build machine's OpenSSL on PATH.
    system = Path(os.environ["SYSTEMROOT"]) / "System32"
    result = subprocess.run(
        [str(package / "folder.exe"), "help"], cwd=package,
        env={**os.environ, "PATH": str(system)}, capture_output=True,
        check=True, timeout=30,
    )
    if b"Folder DIT" not in result.stdout:
        raise RuntimeError("The staged Windows executable failed to display CLI help")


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
    parser.add_argument(
        "--test-windows", action="store_true",
        help="Run the staged folder.exe help with only System32 on PATH before packaging",
    )
    args = parser.parse_args()
    if args.sign_macos and args.platform != "macos":
        parser.error("--sign-macos is only valid with --platform macos")
    if args.test_windows and args.platform != "windows":
        parser.error("--test-windows is only valid with --platform windows")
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
            shutil.copy2(binary, executables / "folder")
            (executables / "folder").chmod(0o755)
            bundle_macos(executables / "folder", contents)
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
            bundle_windows(package, args.arch)
            if args.test_windows:
                smoke_windows(package)
            runtime = "ARM64" if args.arch == "arm64" else "x64"
            platform_notes = (
                f"Built for Windows ({args.arch}).\n"
                "Extract the entire ZIP and keep the DLLs alongside folder.exe.\n"
                "Open folder.exe for FFmpeg setup or download the tools from\n"
                "https://ffmpeg.org/download.html#build-windows\n"
                "Run 'folder.exe help' in a terminal for CLI help.\n"
                f"Install the Microsoft Visual C++ {runtime} Redistributable if Windows\n"
                "reports a missing VCRUNTIME or MSVCP runtime DLL.\n"
                "This test executable is unsigned. Windows may show a reputation prompt.\n"
            )
        notes = (
            "Folder DIT " + version + " - CI test build\n\n" + platform_notes + "\n"
            "FFmpeg is a separate runtime dependency and is not included in this archive.\n"
            "Video features require ffmpeg, ffprobe and ffplay, with H.264/AAC support.\n"
            "FOLDER_FFMPEG, FOLDER_FFPROBE and FOLDER_FFPLAY can each specify a full\n"
            "executable path. No Rust toolchain or database installation is required. OpenSSL 3 is bundled.\n"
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
