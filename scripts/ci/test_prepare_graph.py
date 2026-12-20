"""Check Windows graph library selection without downloading release assets."""
import io
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import prepare_graph


class WindowsGraphTests(unittest.TestCase):
    def test_arm64_requires_its_own_pinned_release_archive(self):
        cache_entry, x64_digest = prepare_graph.ASSETS["windows", "x86_64"]
        _, arm_digest = prepare_graph.ASSETS["windows", "arm64"]
        self.assertRegex(arm_digest, r"^[0-9a-f]{64}$")
        self.assertNotEqual(arm_digest, x64_digest)

        with tempfile.TemporaryDirectory() as temporary:
            cache = Path(temporary)
            existing = cache / f"{x64_digest[:12]}-{cache_entry}"
            existing.write_bytes(b"x64 archive")
            with patch.object(prepare_graph.urllib.request, "urlopen", return_value=io.BytesIO(b"bad archive")) as download:
                with self.assertRaisesRegex(RuntimeError, "checksum"):
                    prepare_graph.prepare("windows", "arm64", cache)
            self.assertEqual(
                download.call_args.args[0],
                f"https://github.com/LadybugDB/ladybug/releases/download/v{prepare_graph.VERSION}/liblbug-static-windows-arm64.zip",
            )
            self.assertEqual(list(cache.iterdir()), [existing])
