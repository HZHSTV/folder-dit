#!/usr/bin/env python3
"""Use checksum-pinned upstream LadybugDB libraries in CI; never use latest."""

import argparse
import hashlib
import os
from pathlib import Path, PurePosixPath
import shutil
import tarfile
import tempfile
import urllib.request
import zipfile

VERSION = "0.22.3"
# Digests published on LadybugDB/ladybug's v0.22.3 GitHub release.
ASSETS = {
    ("macos", "arm64"): ("liblbug-static-osx-arm64.tar.gz", "9a6e6903ed36ad58fbc31412cf4aae6d269b90219137a8e29b47472a89c350c8"),
    ("windows", "x86_64"): ("liblbug-static-windows-x86_64.zip", "341bbf49e849ca290da820e56c208593523f0ab00ac5cde9ccf17a74f209f341"),
    ("linux", "x86_64"): ("liblbug-static-linux-x86_64-compat.tar.gz", "269bdde6173a35ba4a4e885ac187c37965df2becdbc4a48311651d3654f0e07a"),
}


def verify(path, expected):
    with path.open("rb") as source:
        actual = hashlib.file_digest(source, "sha256").hexdigest()
    if actual != expected:
        raise RuntimeError("LadybugDB archive checksum mismatch")


def extract(archive, destination, library):
    # Extract only the required regular files, never archive-supplied paths.
    # Re-extract even on cache hits so cached headers/libraries cannot bypass
    # verification of the original archive.
    required = {"lbug.h", "lbug.hpp", library}
    if archive.suffix == ".zip":
        handle = zipfile.ZipFile(archive)
        members = [(m.filename, m.file_size, m) for m in handle.infolist() if not m.is_dir()]
        open_member = handle.open
    else:
        handle = tarfile.open(archive)
        members = [(m.name, m.size, m) for m in handle.getmembers() if m.isfile()]
        open_member = handle.extractfile
    with handle:
        selected = {}
        for name, size, member in members:
            basename = PurePosixPath(name).name
            if basename in required:
                if basename in selected or not 0 < size <= 4 * 1024**3:
                    raise RuntimeError("Invalid or duplicate LadybugDB archive member")
                selected[basename] = member
        if set(selected) != required:
            raise RuntimeError("LadybugDB archive is missing its library or header")
        for name, member in selected.items():
            with open_member(member) as source, (destination / name).open("wb") as output:
                shutil.copyfileobj(source, output)


def prepare(platform, arch, cache):
    asset, digest = ASSETS[(platform, arch)]
    cache.mkdir(parents=True, exist_ok=True)
    archive = cache / f"{digest[:12]}-{asset}"
    if not archive.exists():
        url = f"https://github.com/LadybugDB/ladybug/releases/download/v{VERSION}/{asset}"
        with tempfile.TemporaryDirectory(dir=cache) as temporary:
            staged = Path(temporary) / asset
            with urllib.request.urlopen(url, timeout=60) as source, staged.open("wb") as output:
                size = 0
                while chunk := source.read(1024 * 1024):
                    size += len(chunk)
                    if size > 512 * 1024**2:
                        raise RuntimeError("LadybugDB download exceeded its size limit")
                    output.write(chunk)
            verify(staged, digest)
            os.replace(staged, archive)
    verify(archive, digest)
    destination = cache / f"v{VERSION}-{platform}-{arch}-{digest[:12]}"
    destination.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=cache) as temporary:
        staged = Path(temporary)
        extract(archive, staged, "lbug.lib" if platform == "windows" else "liblbug.a")
        for path in staged.iterdir():
            os.replace(path, destination / path.name)
    return destination.resolve()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--platform", choices=("macos", "windows", "linux"), required=True)
    parser.add_argument("--arch", choices=("arm64", "x86_64"), required=True)
    parser.add_argument("--cache", type=Path, default=Path(".cache/lbug-native"))
    arguments = parser.parse_args()
    destination = prepare(arguments.platform, arguments.arch, arguments.cache)
    if any(c in str(destination) for c in "\r\n"):
        raise RuntimeError("Invalid native-library directory")
    settings = f"LBUG_LIBRARY_DIR={destination}\nLBUG_INCLUDE_DIR={destination}\n"
    if env_file := os.environ.get("GITHUB_ENV"):
        with open(env_file, "a", encoding="utf-8") as output:
            output.write(settings)
    print(f"Using verified LadybugDB {VERSION} ({arguments.platform}/{arguments.arch})")
    print(settings, end="")


if __name__ == "__main__":
    main()
