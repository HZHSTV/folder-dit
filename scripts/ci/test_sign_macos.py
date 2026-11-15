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
            "APPLE_ID": "developer@example.invalid",
            "APPLE_APP_SPECIFIC_PASSWORD": "abcd-efgh-ijkl-mnop",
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
            ("GITHUB_EVENT_NAME", "pull_request_target"),
            ("GITHUB_EVENT_NAME", "schedule"), ("GITHUB_EVENT_NAME", "workflow_run"),
            ("GITHUB_REF", "refs/heads/feature"),
            ("GITHUB_REF", "refs/tags/main"), ("SIGN_MACOS", "false"),
        ]
        with patch.object(sign_macos, "run") as execute:
            for key, value in cases:
                with self.subTest(key=key, value=value), patch.dict(os.environ, {key: value}):
                    with self.assertRaisesRegex(RuntimeError, "enabled macOS CI"):
                        sign_macos.sign_and_notarize(self.app)
            execute.assert_not_called()
        self.assertFalse(sign_macos.workspace().exists())

    def test_allowed_push_and_manual_builds_sign_and_clean_credentials(self):
        for event, ref in (("push", "refs/heads/main"),
                           ("workflow_dispatch", "refs/heads/main"),
                           ("workflow_dispatch", "refs/heads/develop")):
            with self.subTest(event=event, ref=ref), \
                    patch.dict(os.environ, {"GITHUB_EVENT_NAME": event, "GITHUB_REF": ref}), \
                    patch.object(sign_macos, "run", side_effect=self.command):
                self.commands.clear()
                sign_macos.sign_and_notarize(self.app)
                self.assertTrue(any(c[:3] == ["xcrun", "notarytool", "submit"] for c in self.commands))
                self.assertTrue(any(c[:2] == ["security", "delete-keychain"] for c in self.commands))
                self.assertFalse(sign_macos.workspace().exists())

    def test_push_and_manual_build_require_allowed_ref_macos_and_opt_in_before_credentials(self):
        with patch.object(sign_macos, "run") as execute, \
                patch.object(sign_macos, "write_secret") as write:
            for event in ("push", "workflow_dispatch"):
                with self.subTest(event=event), patch.dict(os.environ, {"GITHUB_EVENT_NAME": event}):
                    for variable, value in (("GITHUB_REF", "refs/heads/feature"),
                                            ("GITHUB_REF", "refs/tags/main"),
                                            ("GITHUB_REF", "refs/pull/33/merge"),
                                            ("SIGN_MACOS", "false"),
                                            ("SIGN_MACOS", ""),
                                            ("GITHUB_ACTIONS", "false")):
                        with self.subTest(variable=variable, value=value), \
                                patch.dict(os.environ, {variable: value}):
                            with self.assertRaisesRegex(RuntimeError, "enabled macOS CI"):
                                sign_macos.sign_and_notarize(self.app)
                    for platform in ("win32", "linux"):
                        with self.subTest(platform=platform), patch.object(sign_macos.sys, "platform", platform):
                            with self.assertRaisesRegex(RuntimeError, "enabled macOS CI"):
                                sign_macos.sign_and_notarize(self.app)
            for event, enabled in (("push", "true"), ("workflow_dispatch", "false"),
                                   ("pull_request", "true"), ("schedule", "true")):
                with self.subTest(develop_event=event, enabled=enabled), \
                        patch.dict(os.environ, {"GITHUB_REF": "refs/heads/develop",
                                                "GITHUB_EVENT_NAME": event,
                                                "SIGN_MACOS": enabled}):
                    with self.assertRaisesRegex(RuntimeError, "enabled macOS CI"):
                        sign_macos.sign_and_notarize(self.app)
            execute.assert_not_called()
            write.assert_not_called()
        self.assertFalse(sign_macos.workspace().exists())

    def test_missing_credentials_and_mismatched_team_fail_closed(self):
        with patch.object(sign_macos, "run") as execute:
            for name in ("APPLE_ID", "APPLE_APP_SPECIFIC_PASSWORD"):
                for value in ("", "   "):
                    with self.subTest(name=name, value=value), patch.dict(os.environ, {name: value}):
                        with self.assertRaisesRegex(RuntimeError, "Missing signing secrets: " + name):
                            sign_macos.sign_and_notarize(self.app)
            execute.assert_not_called()
        self.assertFalse(sign_macos.workspace().exists())
        with patch.dict(os.environ, {"APPLE_TEAM_ID": "B123456789"}):
            with self.assertRaisesRegex(RuntimeError, "Expected one valid"):
                sign_macos.signing_identity(self.command(["security", "find-identity"]))

    def test_signs_nested_binary_then_bundle_and_staples_before_success(self):
        frameworks = self.app / "Contents/Frameworks"
        frameworks.mkdir()
        libraries = [frameworks / name for name in ("libcrypto.3.dylib", "libssl.3.dylib")]
        for library in libraries:
            library.write_bytes(b"test library")
        with patch.object(sign_macos, "run", side_effect=self.command):
            sign_macos.sign_and_notarize(self.app)
        signs = [c for c in self.commands if c[:2] == ["codesign", "--force"]]
        self.assertEqual([c[-1] for c in signs], [*map(str, libraries), str(self.app / "Contents/MacOS/folder"), str(self.app)])
        self.assertTrue(all("runtime" in c and "--timestamp" in c for c in signs))
        staple = next(i for i, c in enumerate(self.commands) if c[:3] == ["xcrun", "stapler", "staple"])
        assessment = next(i for i, c in enumerate(self.commands) if c[0] == "spctl")
        self.assertLess(staple, assessment)
        self.assertIn(["security", "list-keychains", "-d", "user", "-s", "/test/login.keychain-db"], self.commands)
        self.assertTrue(any(c[:2] == ["security", "delete-keychain"] for c in self.commands))
        self.assertFalse(sign_macos.workspace().exists())

    def test_notarization_uses_password_profile_in_temporary_keychain(self):
        with patch.object(sign_macos, "run", side_effect=self.command), \
                patch.object(sign_macos, "write_secret", wraps=sign_macos.write_secret) as write:
            sign_macos.sign_and_notarize(self.app)
        write.assert_called_once_with(sign_macos.workspace() / "certificate.p12",
                                      "MACOS_SIGNING_CERTIFICATE_BASE64")
        store = next(c for c in self.commands if c[:3] == ["xcrun", "notarytool", "store-credentials"])
        submit = next(c for c in self.commands if c[:3] == ["xcrun", "notarytool", "submit"])
        self.assertEqual(store[store.index("--apple-id") + 1], self.environment["APPLE_ID"])
        self.assertEqual(store[store.index("--team-id") + 1], self.environment["APPLE_TEAM_ID"])
        self.assertEqual(store[store.index("--password") + 1], self.environment["APPLE_APP_SPECIFIC_PASSWORD"])
        self.assertEqual(submit[submit.index("--keychain-profile") + 1], store[3])
        for command in (store, submit):
            self.assertEqual(command[command.index("--keychain") + 1],
                             str(sign_macos.workspace() / "signing.keychain-db"))
            self.assertFalse(set(command) & {"--key", "--key-id", "--issuer", "--sync"})
        self.assertLess(self.commands.index(store), self.commands.index(submit))
        self.assertNotIn(self.environment["APPLE_APP_SPECIFIC_PASSWORD"], submit)
        self.assertNotIn("--password", submit)

    def test_password_validation_failure_cleans_keychain_before_signing(self):
        def failed(arguments, timeout=120):
            result = self.command(arguments, timeout)
            if arguments[:3] == ["xcrun", "notarytool", "store-credentials"]:
                raise RuntimeError("credential validation failed")
            return result
        with patch.object(sign_macos, "run", side_effect=failed):
            with self.assertRaisesRegex(RuntimeError, "credential validation failed"):
                sign_macos.sign_and_notarize(self.app)
        self.assertFalse(any(c[0] == "codesign" or c[:3] == ["xcrun", "notarytool", "submit"]
                             for c in self.commands))
        self.assertTrue(any(c[:2] == ["security", "delete-keychain"] for c in self.commands))
        self.assertFalse(sign_macos.workspace().exists())

    def test_notary_auth_errors_and_timeouts_do_not_expose_credentials(self):
        apple_id = self.environment["APPLE_ID"]
        password = self.environment["APPLE_APP_SPECIFIC_PASSWORD"]
        command = ["xcrun", "notarytool", "store-credentials", "test",
                   "--apple-id", apple_id, "--password", password]
        for error in (False, True):
            with self.subTest(timeout=error):
                result = subprocess.CompletedProcess(command, 1, apple_id, password)
                with patch.object(sign_macos.subprocess, "run", return_value=result,
                                  side_effect=subprocess.TimeoutExpired(command, 120) if error else None) as execute:
                    with self.assertRaises(RuntimeError) as failure:
                        sign_macos.run(command)
                self.assertNotIn(apple_id, str(failure.exception))
                self.assertNotIn(password, str(failure.exception))
                for name in sign_macos.SECRET_NAMES:
                    self.assertNotIn(name, execute.call_args.kwargs["env"])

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
