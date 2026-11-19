"""Build an exact cache key for the native runner's headless test executables."""

import hashlib
import json
import os
from pathlib import Path
import subprocess
import tomllib


def dependency_inputs(metadata, lock):
    packages = {p["id"]: p for p in metadata["packages"]}
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    root = Path(metadata["workspace_root"])
    checksums = {(p.get("source"), p["name"], p["version"]): p.get("checksum")
                 for p in lock["package"]}

    def identity(package_id):
        package = packages[package_id]
        source = package["source"]
        if source is None:
            source = Path(package["manifest_path"]).parent.relative_to(root).as_posix()
        return (source, package["name"], package["version"])

    # cargo metadata can list packages that are unreachable on this target.
    # Include all active edges, features and checksums, including build dependencies.
    pending = [metadata["resolve"]["root"]]
    graph = {}
    while pending:
        package_id = pending.pop()
        if package_id in graph:
            continue
        node = nodes[package_id]
        key = identity(package_id)
        edges = []
        for dependency in node["deps"]:
            kinds = sorted((kind["kind"] or "", kind["target"] or "")
                           for kind in dependency["dep_kinds"])
            edges.append((dependency["name"], identity(dependency["pkg"]), kinds))
        graph[package_id] = (key, checksums.get(key), sorted(node["features"]), sorted(edges))
        pending.extend(d["pkg"] for d in node["deps"])
    return sorted(graph.values())


def source_inputs():
    # Include file names as well as bytes. All tracked build scripts, vendored
    # sources and fixtures participate. Cargo.lock is represented by its resolved
    # graph above. The generated browser assets are outside the Git index.
    names = subprocess.check_output(["git", "ls-files", "-z"]).split(b"\0")
    paths = {Path(os.fsdecode(n)) for n in names if n and n != b"Cargo.lock"}
    paths.update(p for p in Path("desktop/dist").rglob("*") if p.is_file())
    fingerprints = []
    for path in sorted(paths):
        with path.open("rb") as stream:
            fingerprints.append((path.as_posix(), hashlib.file_digest(stream, "sha256").hexdigest()))
    return fingerprints


def cache_key():
    rustc = subprocess.check_output(["rustc", "-vV"], text=True)
    host = next(line.removeprefix("host: ") for line in rustc.splitlines() if line.startswith("host: "))
    metadata = json.loads(subprocess.check_output([
        "cargo", "metadata", "--format-version", "1", "--locked",
        "--no-default-features", "--filter-platform", host,
    ]))
    with Path("Cargo.lock").open("rb") as stream:
        graph = dependency_inputs(metadata, tomllib.load(stream))

    openssl = Path(os.environ["OPENSSL_ROOT_DIR"]) / "bin" / ("openssl.exe" if os.name == "nt" else "openssl")
    settings = {name: os.environ.get(name, "") for name in (
        "ImageOS", "ImageVersion", "RUNNER_ARCH", "CC", "CXX", "CFLAGS", "CXXFLAGS",
        "LDFLAGS", "MACOSX_DEPLOYMENT_TARGET", "SDKROOT", "OPENSSL_DIR", "OPENSSL_ROOT_DIR",
    )}
    settings.update((name, value) for name, value in os.environ.items()
                    if name in ("CARGO_INCREMENTAL", "CARGO_ENCODED_RUSTFLAGS", "RUSTFLAGS")
                    or name.startswith(("CARGO_PROFILE_", "CARGO_TARGET_", "CARGO_BUILD_")))
    inputs = [rustc, subprocess.check_output([str(openssl), "version"], text=True),
              settings, graph, source_inputs()]
    digest = hashlib.sha256(json.dumps(inputs, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
    return f"folder-regressions-v1-{host}-{digest}"


if __name__ == "__main__":
    print(f"key={cache_key()}")
