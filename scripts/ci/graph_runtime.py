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


def bundle_windows(package):
    root = Path(os.environ.get("OPENSSL_ROOT_DIR", r"C:\Program Files\OpenSSL"))
    for name in ("libssl-3-x64.dll", "libcrypto-3-x64.dll"):
        source = root / "bin" / name
        if not source.is_file():
            raise RuntimeError("Missing graph runtime library: " + str(source))
        shutil.copy2(source, package / name)
    license_file = next((root / name for name in ("LICENSE.txt", "LICENSE", "license.txt")
                         if (root / name).is_file()), None)
    if license_file is None:
        raise RuntimeError("OpenSSL license was not found")
    shutil.copy2(license_file, package / "OpenSSL-LICENSE.txt")
