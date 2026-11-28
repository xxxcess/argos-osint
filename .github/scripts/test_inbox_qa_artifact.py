"""Artifact routing preserves the attempt that supplied the bundled worker."""
import unittest

from inbox_qa_artifact import find_artifact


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
