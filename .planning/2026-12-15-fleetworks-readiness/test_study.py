import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import study


class StudyTests(unittest.TestCase):
    def setUp(self):
        self.candidate = {"revision": "e" * 40, "packages": {
            target: str(index) * 64 for index, target in enumerate(study.TARGETS, 1)
        }}
        self.rows = []
        for i in range(20):
            target = "x86_64-unknown-linux-gnu" if i < 10 else ("aarch64-apple-darwin" if i % 2 else "x86_64-apple-darwin")
            self.rows.append({"token": f"secret-{i}", "target": target,
                              "package_sha256": self.candidate["packages"][target],
                              "A": "reopened", "B": "reopened"})
        self.data = {"revision": self.candidate["revision"], "participants": self.rows}

    def test_count_all_abandonments_and_assisted_attempts(self):
        self.rows[0]["A"] = "abandoned"
        self.rows[1]["B"] = "assisted"
        self.rows[10]["B"] = "wrong_result"
        report = study.aggregate(self.candidate, self.data)
        self.assertTrue(report["threshold_met"])
        self.assertNotIn("secret-", json.dumps(report))
        self.assertEqual(report["outcomes"]["linux"]["A"]["reopened"], 9)
        self.rows[11]["B"] = "not_reopened"
        self.assertFalse(study.aggregate(self.candidate, self.data)["threshold_met"])

    def test_reject_stale_packages_duplicate_or_missing_people_and_invalid_outcomes(self):
        for field, value in (("package_sha256", "0" * 64), ("token", "secret-1"),
                             ("A", True), ("target", "other")):
            with self.subTest(field=field):
                original = self.rows[0][field]
                self.rows[0][field] = value
                with self.assertRaises(ValueError):
                    study.aggregate(self.candidate, self.data)
                self.rows[0][field] = original
        with self.assertRaises(ValueError):
            study.aggregate(self.candidate, dict(self.data, revision="f" * 40))
        self.rows.pop()
        with self.assertRaises(ValueError):
            study.aggregate(self.candidate, self.data)

    def test_release_inventory_uses_archive_digest_and_omits_private_metadata(self):
        inventory = dict(self.candidate, profile="release", packages={
            target: {"sha256": sha, "archive": "private-path"}
            for target, sha in self.candidate["packages"].items()
        })
        report = study.aggregate(inventory, self.data)
        self.assertEqual(report["packages"], self.candidate["packages"])
        self.assertNotIn("private-path", json.dumps(report))
        with self.assertRaises(ValueError):
            study.aggregate(dict(inventory, profile="debug"), self.data)

    def test_bad_input_does_not_echo_tokens(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "private.json"
            path.write_text('{"secret-token":1,"secret-token":2}', encoding="utf-8")
            proc = subprocess.run([sys.executable, str(Path(study.__file__)), path, path],
                                  capture_output=True, check=False)
        self.assertEqual(proc.returncode, 2)
        self.assertNotIn(b"secret-token", proc.stderr + proc.stdout)
