"""Verify version separation without building native binaries."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

import fleetworks_nightly_versions as versions

TARGET = "x86_64-unknown-linux-gnu"


class VersionsTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.git("init", "-q")
        self.git("config", "user.email", "test@example.invalid")
        self.git("config", "user.name", "Version Test")
        self.write("version.txt", "1.0.0")
        for path in ("apps/fleetworks-desktop/src/venture.rs",
                     "apps/fleetworks-desktop/src/analysis.rs",
                     "crates/fleetworks-bbk-engine/src/lib.rs",
                     "apps/fleetworks-vigil/src/main.rs",
                     "crates/fleetworks-launch/src/ipc.rs"):
            self.write(path, "initial")
        self.initial = self.commit()

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.root).decode().strip()

    def write(self, path, value):
        destination = self.root / path
        destination.parent.mkdir(parents=True, exist_ok=True)
        destination.write_text(value)

    def commit(self):
        self.git("add", ".")
        self.git("commit", "-qm", "fixture")
        return self.git("rev-parse", "HEAD")

    def product(self, revision):
        return versions.product_versions(revision, root=self.root)

    def test_git_paths_preserve_unicode_names_and_exclude_test_sources(self):
        before = self.product(self.initial)
        base = "apps/fleetworks-desktop/src/東京/"
        for name in ("test.rs", "tests.rs", "nested_tests.rs", "test/logic.rs", "tests/view.rs"):
            self.write(base + name, "fixture")
        self.assertEqual(self.product(self.commit()), before)
        self.write(base + "view.rs", "runtime")
        after = self.product(self.commit())
        self.assertEqual({p for p in before if before[p] != after[p]}, {"workstation"})

    def test_owned_changes_are_independent(self):
        before = self.product(self.initial)
        self.write("crates/fleetworks-bbk-engine/src/lib.rs", "new BBK")
        after = self.product(self.commit())
        self.assertEqual({p for p in before if before[p] != after[p]}, {"bbk"})
        self.write("crates/fleetworks-launch/src/ipc.rs", "new IPC")
        self.assertEqual(after, self.product(self.commit()))
        self.write("apps/fleetworks-desktop/src/analysis.rs", "new analysis")
        last = self.product(self.commit())
        self.assertEqual({p for p in last if last[p] != after[p]}, {"workstation"})

    def test_build_and_installer_separation_with_reuse(self):
        keys = dict(venture="1"*64, embedded="2"*64, assistant="3"*64,
                    bbk="4"*64, vigil="5"*64)
        old = self.initial
        self.write("README.md", "docs only")
        current = self.commit()
        producer = {"source": old, "run_id": "100", "run_attempt": 1}
        later = {"source": current, "run_id": "101", "run_attempt": 1}
        plan = {"target": TARGET, "keys": keys, "producer": later,
                "sources": {p: producer for p in keys if p != "venture"}}
        with mock.patch.object(versions, "fingerprints", return_value=keys):
            with mock.patch.dict(os.environ, {"GITHUB_RUN_ID": "100", "GITHUB_RUN_ATTEMPT": "1"}):
                before = versions.manifest(TARGET, f"1.0.1-nightly.1.g{old}", old, root=self.root)
            with mock.patch.dict(os.environ, {"GITHUB_RUN_ID": "101", "GITHUB_RUN_ATTEMPT": "1"}):
                after = versions.manifest(TARGET, f"1.0.1-nightly.2.g{current}", current,
                                          root=self.root, plan=plan)
        for p in versions.PRODUCTS:
            self.assertEqual(before["products"][p]["product_version"], after["products"][p]["product_version"])
            self.assertEqual(before["products"][p]["build_version"], after["products"][p]["build_version"])
            self.assertNotEqual(before["products"][p]["installer_version"], after["products"][p]["installer_version"])
        self.assertEqual(after["products"]["bbk"]["components"]["bbk"]["source"], old)
        self.assertEqual(after["products"]["venture"]["components"]["venture"]["source"], current)
        bundle = self.root / "bundle"
        embedded = json.loads(versions.embed(bundle, TARGET, after, ("bbk",)).read_text())
        self.assertEqual(set(embedded["products"]), {"bbk"})
        self.assertEqual(embedded["products"]["bbk"], after["products"]["bbk"])

    def test_build_fingerprint_changes_without_product_source_change(self):
        with mock.patch.dict(os.environ, {"GITHUB_RUN_ID": "101", "GITHUB_RUN_ATTEMPT": "1"}):
            keys = dict.fromkeys(("venture", "embedded", "assistant", "bbk", "vigil"), "a"*64)
            with mock.patch.object(versions, "fingerprints", return_value=keys):
                before = versions.manifest(TARGET, f"1.0.1-nightly.2.g{self.initial}", self.initial, root=self.root)
                keys["embedded"] = "b"*64
                after = versions.manifest(TARGET, f"1.0.1-nightly.2.g{self.initial}", self.initial, root=self.root)
        self.assertEqual({p for p in versions.PRODUCTS
                          if before["products"][p]["build_version"] != after["products"][p]["build_version"]},
                         {"workstation"})
        self.assertEqual(before["products"]["workstation"]["product_version"],
                         after["products"]["workstation"]["product_version"])


if __name__ == "__main__":
    unittest.main()
