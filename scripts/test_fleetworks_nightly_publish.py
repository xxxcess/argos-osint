import hashlib
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import fleetworks_nightly_publish as publisher


class NightlyRelease(unittest.TestCase):
    sha = "d" * 40

    def setUp(self):
        self.version = publisher.version("1.0.0", "52", self.sha)
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        for target, ext in publisher.TARGETS.items():
            folder = self.root / ("venture-installer-" + target)
            folder.mkdir()
            (folder / f"Venture-{self.version}-{target}.{ext}").write_bytes(target.encode())

    def test_identity_and_required_platforms(self):
        self.assertEqual(self.version, "1.0.1-nightly.52.g" + self.sha)
        for value in ("0", "2.3", "", "abc"):
            with self.assertRaises(ValueError):
                publisher.version("1.0.0", value, self.sha)
        data, files = publisher.inventory(self.root, self.version, self.sha)
        self.assertEqual(len(files), 3)
        self.assertEqual(data["channel"], "nightly")
        for entry, file in zip(data["packages"], files):
            self.assertEqual(entry["sha256"], hashlib.sha256(file.read_bytes()).hexdigest())
        files.pop().unlink()
        with self.assertRaises(ValueError):
            publisher.inventory(self.root, self.version, self.sha)

    @patch.dict(os.environ, GITHUB_EVENT_NAME="pull_request")
    def test_no_pr_publication(self):
        with self.assertRaises(ValueError):
            publisher.publish(self.root, self.version, self.sha)

    def test_verify_remote_before_publication(self):
        env = dict(GITHUB_EVENT_NAME="push", GITHUB_REPOSITORY=publisher.REPO, GITHUB_RUN_NUMBER="52",
                   GITHUB_REF="refs/heads/nightly", GITHUB_SHA=self.sha)
        endpoint = f"https://api.github.com/repos/{publisher.REPO}/releases/24"
        def read(command, **kwargs):
            if command[0] == "git":
                return self.sha
            if command[1] == "release":
                return endpoint
            items = [dict(name=p.name, digest="sha256:" + hashlib.sha256(p.read_bytes()).hexdigest())
                     for p in self.root.rglob("*") if p.is_file()]
            if bad:
                items[0]["digest"] = "wrong"
            return json.dumps(dict(tag_name="venture-suite-v" + self.version,
                                   draft=True, prerelease=True, target_commitish=self.sha, assets=items))
        for bad in (True, False):
            with patch.dict(os.environ, env), patch("subprocess.check_output", side_effect=read), \
                    patch("subprocess.run") as run:
                if bad:
                    with self.assertRaises(ValueError):
                        publisher.publish(self.root, self.version, self.sha)
                    self.assertEqual(run.call_count, 1)
                else:
                    publisher.publish(self.root, self.version, self.sha)
                    self.assertIn("draft=false", run.call_args.args[0])
                    self.assertIn("prerelease=true", run.call_args.args[0])
