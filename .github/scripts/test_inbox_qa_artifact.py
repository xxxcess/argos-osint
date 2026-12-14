"""Artifact routing preserves the attempt that supplied the bundled worker."""
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from inbox_qa_artifact import find_artifact, main


class InboxArtifactTests(unittest.TestCase):
    def test_smoke_recovers_the_pack_attempt_used_by_the_app(self):
        family = "Fleetworks-Inbox-QA-Pack-x86_64-apple-darwin"
        head = "a" * 40
        run_id = "123"
        artifacts = [
            {"id": attempt, "name": f"{family}-{head}-{run_id}.{attempt}", "expired": False}
            for attempt in (1, 3, 4)
        ]
        self.assertEqual(find_artifact(artifacts, family, head, run_id, 3), (3, 3))
        self.assertEqual(find_artifact(artifacts, family, head, run_id, 3, 1), (1, 1))
        for attempt in (2, 4):
            with self.subTest(attempt=attempt), self.assertRaisesRegex(ValueError, "No verified"):
                find_artifact(artifacts, family, head, run_id, 3, attempt)

    def test_selects_the_github_source_run_and_attempt_when_launched_from_depot(self):
        head = "a" * 40
        family = "Fleetworks-Inbox-QA-Pack-x86_64-unknown-linux-gnu"
        artifacts = [
            {"id": attempt, "name": f"{family}-{head}-123.{attempt}", "expired": False}
            for attempt in (1, 2, 3)
        ]
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "outputs"
            env = {"FLEETWORKS_HEAD": head, "GITHUB_RUN_ID": "depot-run", "GITHUB_RUN_ATTEMPT": "1",
                   "GITHUB_REPOSITORY": "example/fleetworks", "GITHUB_OUTPUT": str(output)}
            with patch.dict(os.environ, env), patch.object(sys, "argv", [
                "inbox_qa_artifact.py", "--family", family, "--run-id", "123", "--max-attempt", "2",
            ]), patch("inbox_qa_artifact.subprocess.check_output",
                     return_value=json.dumps([{"artifacts": artifacts}])) as github_api:
                main()
                self.assertIn("repos/example/fleetworks/actions/runs/123/artifacts?per_page=100",
                              github_api.call_args.args[0])
            self.assertEqual(output.read_text(), "id=2\nattempt=2\n")
