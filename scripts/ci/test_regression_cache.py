"""Guard the platform-specific cache key against stale and unnecessary hits."""

from contextlib import chdir
from copy import deepcopy
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import regression_cache


class RegressionCacheTests(unittest.TestCase):
    def test_key_follows_only_reachable_packages_and_their_features_and_checksums(self):
        registry = "registry+test"
        metadata = {
            "workspace_root": str(Path.cwd()),
            "packages": [
                {"id": "root", "name": "folder", "version": "1", "source": None,
                 "manifest_path": str(Path.cwd() / "Cargo.toml")},
                *[{"id": name, "name": name, "version": "1", "source": registry}
                  for name in ("active", "other")],
            ],
            "resolve": {"root": "root", "nodes": [
                {"id": "root", "features": [], "deps": [
                    {"name": "alias", "pkg": "active", "dep_kinds": [{"kind": "build", "target": None}]}]},
                {"id": "active", "features": ["default"], "deps": []},
                {"id": "other", "features": ["default"], "deps": []},
            ]},
        }
        lock = {"package": [
            {"name": name, "version": "1", "source": registry, "checksum": "initial"}
            for name in ("active", "other")
        ]}
        original = regression_cache.dependency_inputs(metadata, lock)
        lock["package"][1]["checksum"] = "unreachable"
        self.assertEqual(original, regression_cache.dependency_inputs(metadata, lock))
        changed = deepcopy(metadata)
        changed["resolve"]["nodes"][1]["features"].append("new")
        self.assertNotEqual(original, regression_cache.dependency_inputs(changed, lock))
        lock["package"][0]["checksum"] = "changed"
        self.assertNotEqual(original, regression_cache.dependency_inputs(metadata, lock))

    def test_generated_asset_name_and_bytes_affect_fingerprint(self):
        with tempfile.TemporaryDirectory() as directory, chdir(directory), \
                patch.object(regression_cache.subprocess, "check_output", return_value=b"Cargo.lock\0"):
            asset = Path("desktop/dist/index.html")
            asset.parent.mkdir(parents=True)
            asset.write_bytes(b"first")
            before = regression_cache.source_inputs()
            asset.write_bytes(b"second")
            self.assertNotEqual(before, regression_cache.source_inputs())
            changed = regression_cache.source_inputs()
            asset.rename(asset.with_name("new.html"))
            self.assertNotEqual(changed, regression_cache.source_inputs())
