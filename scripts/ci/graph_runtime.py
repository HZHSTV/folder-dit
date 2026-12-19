"""Bundle LadybugDB's OpenSSL 3 runtime, without downloading dependencies."""
import os
from pathlib import Path
import shutil
import subprocess


def linked_libraries(binary):
    output = subprocess.run(["otool", "-L", str(binary)], check=True,
                            capture_output=True, text=True).stdout
    return [line.strip().split(" (", 1)[0] for line in output.splitlines()[1:]]


def bundle_macos(binary, contents):
    libraries = [Path(path) for path in linked_libraries(binary)
                 if Path(path).name in ("libssl.3.dylib", "libcrypto.3.dylib")]
    if {p.name for p in libraries} != {"libssl.3.dylib", "libcrypto.3.dylib"}:
        raise RuntimeError("Expected both OpenSSL 3 libraries in the graph executable")
    frameworks = contents / "Frameworks"
    frameworks.mkdir()
    for source in libraries:
        if not source.is_absolute() or not source.is_file():
            raise RuntimeError("OpenSSL dependency must resolve to an installed absolute path")
        destination = frameworks / source.name
        shutil.copy2(source, destination)
        destination.chmod(0o755)
        subprocess.run(["install_name_tool", "-id", "@rpath/" + source.name, str(destination)], check=True)
    for target in [binary, *frameworks.glob("*.dylib")]:
        for link in linked_libraries(target):
            name = Path(link).name
            if name in {p.name for p in libraries}:
                local = ("@executable_path/../Frameworks/" if target == binary else "@loader_path/") + name
                subprocess.run(["install_name_tool", "-change", link, local, str(target)], check=True)
        # Relocation invalidates existing ad-hoc signatures. Developer ID signing
        # replaces these later, after all nested libraries have been finalized.
        subprocess.run(["codesign", "--force", "--sign", "-", str(target)], check=True)
    license_file = libraries[0].parent.parent / "LICENSE.txt"
    if not license_file.is_file():
        raise RuntimeError("OpenSSL license was not found")
    # macOS treats every file in Frameworks as nested code during signing.
    resources = contents / "Resources"
    resources.mkdir(exist_ok=True)
    shutil.copy2(license_file, resources / "OpenSSL-LICENSE.txt")
    for target in [binary, *frameworks.glob("*.dylib")]:
        if any(link.startswith(("/opt/", "/usr/local/")) for link in linked_libraries(target)):
            raise RuntimeError("Packaged executable still depends on a build-machine library")


def require_windows_arch(path, arch):
    # Windows on Arm can run an x64 executable under emulation. Check the
    # staged files' PE machine fields even when the smoke test succeeds.
    with path.open("rb") as binary:
        dos = binary.read(64)
        offset = int.from_bytes(dos[60:64], "little")
        if dos[:2] != b"MZ" or len(dos) != 64 or offset < 64:
            raise RuntimeError(f"Invalid DOS header in {path.name}")
        binary.seek(offset)
        header = binary.read(24)
    if header[:4] != b"PE\0\0" or len(header) != 24:
        raise RuntimeError(f"Invalid PE header in {path.name}")
    machine = int.from_bytes(header[4:6], "little")
    if machine != {"arm64": 0xAA64, "x86_64": 0x8664}[arch]:
        raise RuntimeError(f"Expected {arch} for {path.name}, found PE machine {machine:#06x}")


def bundle_windows(package, arch):
    require_windows_arch(package / "folder.exe", arch)
    root = Path(os.environ.get("OPENSSL_ROOT_DIR", r"C:\Program Files\OpenSSL"))
    suffix = {"arm64": "arm64", "x86_64": "x64"}[arch]
    for name in (f"libssl-3-{suffix}.dll", f"libcrypto-3-{suffix}.dll"):
        source = root / "bin" / name
        if not source.is_file():
            raise RuntimeError("Missing graph runtime library: " + str(source))
        shutil.copy2(source, package / name)
        require_windows_arch(package / name, arch)
    licenses = ("LICENSE.txt", "LICENSE", "license.txt", "share/openssl/copyright")
    license_file = next((root / name for name in licenses if (root / name).is_file()), None)
    if license_file is None:
        raise RuntimeError("OpenSSL license was not found")
    shutil.copy2(license_file, package / "OpenSSL-LICENSE.txt")
