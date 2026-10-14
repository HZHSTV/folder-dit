"""Exercise credential boundaries and publication gates without real signing keys."""

import base64
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import sign_macos


class SigningTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name).resolve()
        self.app = self.root / "Folder DIT.app"
        binary = self.app / "Contents/MacOS/folder"
        binary.parent.mkdir(parents=True)
        binary.write_bytes(b"test executable")
        self.environment = {
            "GITHUB_ACTIONS": "true", "GITHUB_EVENT_NAME": "workflow_dispatch",
            "GITHUB_REF": "refs/heads/main", "SIGN_MACOS": "true",
            "RUNNER_TEMP": str(self.root),
            "MACOS_SIGNING_CERTIFICATE_BASE64": base64.b64encode(b"fake cert").decode(),
            "MACOS_SIGNING_CERTIFICATE_PASSWORD": "DO-NOT-LOG-THIS",
            "MACOS_SIGNING_IDENTITY": "Developer ID Application: Test (A123456789)",
            "APPLE_TEAM_ID": "A123456789",
            "APPLE_API_KEY_BASE64": base64.b64encode(b"fake private key").decode(),
            "APPLE_API_KEY_ID": "K123456789",
            "APPLE_API_ISSUER_ID": "11111111-2222-3333-4444-555555555555",
        }
        self.addCleanup(patch.stopall)
        patch.dict(os.environ, self.environment, clear=True).start()
        patch.object(sign_macos.sys, "platform", "darwin").start()
        self.commands = []

    def command(self, arguments, timeout=120):
        arguments = [str(value) for value in arguments]
        self.commands.append(arguments)
        if arguments[:4] == ["security", "list-keychains", "-d", "user"] and len(arguments) == 4:
            return '"/test/login.keychain-db"\n'
        if arguments[:2] == ["security", "create-keychain"]:
            Path(arguments[-1]).touch()
        if arguments[:2] == ["security", "find-identity"]:
            return '1) ' + 'A' * 40 + ' "Developer ID Application: Test (A123456789)"'
        if arguments[:3] == ["xcrun", "notarytool", "submit"]:
            return '{"id":"test-submission", "status":"Accepted"}'
        return ""

    def test_rejects_untrusted_invocations_before_accessing_credentials(self):
        cases = [
            ("GITHUB_ACTIONS", "false"), ("GITHUB_EVENT_NAME", "pull_request"),
            ("GITHUB_EVENT_NAME", "push"), ("GITHUB_REF", "refs/heads/feature"),
            ("GITHUB_REF", "refs/tags/main"), ("SIGN_MACOS", "false"),
        ]
        with patch.object(sign_macos, "run") as execute:
            for key, value in cases:
                with self.subTest(key=key, value=value), patch.dict(os.environ, {key: value}):
                    with self.assertRaisesRegex(RuntimeError, "manually requested"):
                        sign_macos.sign_and_notarize(self.app)
            execute.assert_not_called()
        self.assertFalse(sign_macos.workspace().exists())

    def test_missing_credentials_and_mismatched_team_fail_closed(self):
        with patch.dict(os.environ, {"APPLE_API_KEY_BASE64": ""}):
            with self.assertRaisesRegex(RuntimeError, "Missing signing secrets"):
                sign_macos.validate_request()
        with patch.dict(os.environ, {"APPLE_TEAM_ID": "B123456789"}):
            with self.assertRaisesRegex(RuntimeError, "Expected one valid"):
                sign_macos.signing_identity(self.command(["security", "find-identity"]))

    def test_signs_nested_binary_then_bundle_and_staples_before_success(self):
        with patch.object(sign_macos, "run", side_effect=self.command):
            sign_macos.sign_and_notarize(self.app)
        signs = [c for c in self.commands if c[:2] == ["codesign", "--force"]]
        self.assertEqual([c[-1] for c in signs], [str(self.app / "Contents/MacOS/folder"), str(self.app)])
        self.assertTrue(all("runtime" in c and "--timestamp" in c for c in signs))
        staple = next(i for i, c in enumerate(self.commands) if c[:3] == ["xcrun", "stapler", "staple"])
        assessment = next(i for i, c in enumerate(self.commands) if c[0] == "spctl")
        self.assertLess(staple, assessment)
        self.assertIn(["security", "list-keychains", "-d", "user", "-s", "/test/login.keychain-db"], self.commands)
        self.assertTrue(any(c[:2] == ["security", "delete-keychain"] for c in self.commands))
        self.assertFalse(sign_macos.workspace().exists())

    def test_rejected_notarization_cleans_credentials_without_stapling(self):
        def rejected(arguments, timeout=120):
            result = self.command(arguments, timeout)
            return result.replace('"Accepted"', '"Invalid"')
        with patch.object(sign_macos, "run", side_effect=rejected):
            with self.assertRaisesRegex(RuntimeError, "did not accept"):
                sign_macos.sign_and_notarize(self.app)
        self.assertFalse(any(c[:2] == ["xcrun", "stapler"] for c in self.commands))
        self.assertFalse(sign_macos.workspace().exists())

    def test_import_failure_and_malformed_base64_clean_files(self):
        def failed(arguments, timeout=120):
            if arguments[:2] == ["security", "import"]:
                raise RuntimeError("import failed")
            return self.command(arguments, timeout)
        with patch.object(sign_macos, "run", side_effect=failed):
            with self.assertRaisesRegex(RuntimeError, "import failed"):
                sign_macos.sign_and_notarize(self.app)
        self.assertFalse(sign_macos.workspace().exists())
        with patch.dict(os.environ, {"MACOS_SIGNING_CERTIFICATE_BASE64": "!!"}), \
                patch.object(sign_macos, "run", side_effect=self.command):
            with self.assertRaisesRegex(RuntimeError, "not valid Base64"):
                sign_macos.sign_and_notarize(self.app)
        self.assertFalse(sign_macos.workspace().exists())

    def test_subprocess_failures_do_not_expose_passwords_or_inherit_secrets(self):
        result = subprocess.CompletedProcess([], 1, "DO-NOT-LOG-THIS", "fake private key")
        with patch.object(sign_macos.subprocess, "run", return_value=result) as execute:
            with self.assertRaises(RuntimeError) as failure:
                sign_macos.run(["security", "import", "-P", "DO-NOT-LOG-THIS"])
        self.assertNotIn("DO-NOT-LOG-THIS", str(failure.exception))
        self.assertNotIn("fake private key", str(failure.exception))
        for name in sign_macos.SECRET_NAMES:
            self.assertNotIn(name, execute.call_args.kwargs["env"])

    def test_notary_failure_keeps_safe_submission_id_only(self):
        report = '{"id":"11111111-2222-3333-4444-555555555555", "status":"Invalid", "message":"secret"}'
        result = subprocess.CompletedProcess([], 1, report, "fake private key")
        with patch.object(sign_macos.subprocess, "run", return_value=result):
            with self.assertRaisesRegex(RuntimeError, "Notarization Invalid") as failure:
                sign_macos.run(["xcrun", "notarytool", "submit", "test.zip"])
        self.assertIn("11111111-2222-3333-4444-555555555555", str(failure.exception))
        self.assertNotIn("secret", str(failure.exception))
        self.assertNotIn("fake private key", str(failure.exception))


if __name__ == "__main__":
    unittest.main()
