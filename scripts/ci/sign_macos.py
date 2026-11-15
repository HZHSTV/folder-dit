#!/usr/bin/env python3
"""Developer ID signing for main pushes and opted-in main/develop CI builds."""

import argparse
import base64
import binascii
import json
import os
from pathlib import Path
import re
import secrets
import shlex
import shutil
import subprocess
import sys


SECRET_NAMES = (
    "MACOS_SIGNING_CERTIFICATE_BASE64", "MACOS_SIGNING_CERTIFICATE_PASSWORD",
    "MACOS_SIGNING_IDENTITY", "APPLE_TEAM_ID", "APPLE_ID",
    "APPLE_APP_SPECIFIC_PASSWORD",
)


def run(arguments, timeout=120):
    # Never print command arguments or raw errors: credential setup uses secrets.
    environment = {k: v for k, v in os.environ.items() if k not in SECRET_NAMES}
    label = " ".join(str(value) for value in arguments[:2]) if arguments[0] in ("security", "xcrun") else str(arguments[0])
    try:
        result = subprocess.run(
            [str(value) for value in arguments], check=False, capture_output=True,
            text=True, timeout=timeout, env=environment,
        )
    except (OSError, subprocess.TimeoutExpired):
        raise RuntimeError(f"{label} could not finish; signing stopped") from None
    if result.returncode:
        if arguments[:3] == ["xcrun", "notarytool", "submit"]:
            # Keep a safe lookup ID even when Apple rejects a submission with a
            # nonzero exit code. Never include raw diagnostics or secret values.
            try:
                report = json.loads(result.stdout)
                identifier = report.get("id", "")
                status = report.get("status", "")
                if (re.fullmatch(r"[0-9a-fA-F-]{36}", identifier)
                        and status in ("Accepted", "Invalid", "Rejected", "In Progress")):
                    raise RuntimeError(f"Notarization {status} (submission {identifier})")
            except (ValueError, TypeError, AttributeError):
                pass
        raise RuntimeError(
            f"{label} failed (exit {result.returncode}); signing stopped"
        )
    return result.stdout


def validate_request():
    event = os.environ.get("GITHUB_EVENT_NAME")
    ref = os.environ.get("GITHUB_REF")
    allowed_ref = ref == "refs/heads/main" or (
        ref == "refs/heads/develop" and event == "workflow_dispatch"
    )
    if (sys.platform != "darwin" or os.environ.get("GITHUB_ACTIONS") != "true"
            or event not in ("push", "workflow_dispatch") or not allowed_ref
            or os.environ.get("SIGN_MACOS") != "true"):
        raise RuntimeError("Signing requires an enabled macOS CI main push or manual main/develop build")
    missing = [name for name in SECRET_NAMES if not os.environ.get(name, "").strip()]
    if missing:
        raise RuntimeError("Missing signing secrets: " + ", ".join(missing))
    if not re.fullmatch(r"[A-Z0-9]{10}", os.environ["APPLE_TEAM_ID"]):
        raise RuntimeError("APPLE_TEAM_ID must be a 10-character team identifier")


def workspace():
    root = os.environ.get("RUNNER_TEMP")
    if not root or not Path(root).is_absolute():
        raise RuntimeError("RUNNER_TEMP must be an absolute runner directory")
    return Path(root) / "folder-dit-signing"


def write_secret(path, variable):
    try:
        data = base64.b64decode("".join(os.environ[variable].split()), validate=True)
    except (ValueError, binascii.Error):
        raise RuntimeError(variable + " is not valid Base64") from None
    if not data:
        raise RuntimeError(variable + " decoded to an empty file")
    with path.open("xb") as output:
        path.chmod(0o600)
        output.write(data)


def cleanup():
    directory = workspace()
    if not directory.exists():
        return
    if directory.is_symlink():
        raise RuntimeError("Refusing to clean a symlinked signing directory")
    errors = []
    original = directory / "keychains.json"
    keychain = directory / "signing.keychain-db"
    try:
        if original.exists():
            run(["security", "list-keychains", "-d", "user", "-s",
                 *json.loads(original.read_text(encoding="utf-8"))])
    except RuntimeError as error:
        errors.append(str(error))
    try:
        if keychain.exists():
            run(["security", "delete-keychain", keychain])
    except RuntimeError as error:
        errors.append(str(error))
    finally:
        shutil.rmtree(directory)
    if errors:
        raise RuntimeError("Signing cleanup failed: " + "; ".join(errors))


def signing_identity(output):
    team = os.environ["APPLE_TEAM_ID"]
    requested = os.environ["MACOS_SIGNING_IDENTITY"]
    matches = []
    for digest, name in re.findall(r'([0-9A-Fa-f]{40}) "([^"]+)"', output):
        if (name.startswith("Developer ID Application: ") and name.endswith(f"({team})")
                and (requested == name or requested.upper() == digest.upper())):
            matches.append(digest)
    if len(matches) != 1:
        raise RuntimeError("Expected one valid Developer ID Application identity for APPLE_TEAM_ID")
    return matches[0]


def sign_and_notarize(app):
    validate_request()
    app = app.resolve(strict=True)
    if not (app / "Contents/MacOS/folder").is_file():
        raise RuntimeError("The app bundle is missing its executable")
    directory = workspace()
    directory.mkdir(mode=0o700)  # Refuse to reuse another signing attempt's credentials.
    keychain = directory / "signing.keychain-db"
    certificate = directory / "certificate.p12"
    notary_profile = "folder-dit-notarization"
    try:
        original = shlex.split(run(["security", "list-keychains", "-d", "user"]))
        (directory / "keychains.json").write_text(json.dumps(original), encoding="utf-8")
        write_secret(certificate, "MACOS_SIGNING_CERTIFICATE_BASE64")
        password = secrets.token_urlsafe(32)
        run(["security", "create-keychain", "-p", password, keychain])
        run(["security", "set-keychain-settings", "-lut", "21600", keychain])
        run(["security", "unlock-keychain", "-p", password, keychain])
        run(["security", "import", certificate, "-P",
             os.environ["MACOS_SIGNING_CERTIFICATE_PASSWORD"], "-t", "cert", "-f", "pkcs12",
             "-k", keychain, "-T", "/usr/bin/codesign"])
        run(["security", "set-key-partition-list", "-S", "apple-tool:,apple:,codesign:",
             "-s", "-k", password, keychain])
        run(["security", "list-keychains", "-d", "user", "-s", str(keychain), *original])
        # Validate once and keep the password out of the long-running submit
        # process. The profile lives only in this attempt's temporary keychain.
        run(["xcrun", "notarytool", "store-credentials", notary_profile,
             "--apple-id", os.environ["APPLE_ID"],
             "--team-id", os.environ["APPLE_TEAM_ID"],
             "--password", os.environ["APPLE_APP_SPECIFIC_PASSWORD"],
             "--keychain", keychain])
        identity = signing_identity(run(["security", "find-identity", "-v", "-p",
                                         "codesigning", keychain]))
        for target in (*sorted((app / "Contents/Frameworks").glob("*.dylib")), app / "Contents/MacOS/folder", app):
            run(["codesign", "--force", "--sign", identity, "--keychain", keychain,
                 "--options", "runtime", "--timestamp", target])
        run(["codesign", "--verify", "--deep", "--strict", "--verbose=2", app])
        submission = directory / "notarization.zip"
        run(["ditto", "-c", "-k", "--sequesterRsrc", "--keepParent", app, submission])
        result = json.loads(run([
            "xcrun", "notarytool", "submit", submission,
            "--keychain-profile", notary_profile, "--keychain", keychain,
            "--wait", "--timeout", "30m",
            "--output-format", "json",
        ], timeout=1900))
        submission_id = result.get("id", "unavailable")
        if result.get("status") != "Accepted":
            raise RuntimeError(f"Apple did not accept notarization (submission {submission_id})")
        print(f"Apple accepted notarization (submission {submission_id})", flush=True)
        run(["xcrun", "stapler", "staple", app])
        run(["xcrun", "stapler", "validate", app])
        run(["codesign", "--verify", "--deep", "--strict", "--verbose=2", app])
        run(["spctl", "--assess", "--type", "execute", "--verbose=2", app])
        print("Developer ID signature, stapled ticket and Gatekeeper assessment passed.", flush=True)
    finally:
        cleanup()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--cleanup", action="store_true", required=True)
    parser.parse_args()
    try:
        cleanup()
    except RuntimeError as error:
        sys.exit(str(error))
