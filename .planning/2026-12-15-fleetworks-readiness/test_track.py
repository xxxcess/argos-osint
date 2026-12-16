"""Work item progress must never award qualification credit."""
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import track


class TrackerTests(unittest.TestCase):
    def setUp(self):
        self.data = track.load()
        self.gates, self.ledger, self.receipts, self.rows = self.data
        self.verified = next(item for item in self.rows if item["state"] == "verified")

    def validate(self):
        track.validate(self.ledger, self.receipts, self.rows)

    def test_board_matches_sources(self):
        self.assertEqual((track.KIT / "work.md").read_text(encoding="utf8"), track.render(self.data))

    def test_missing_gate(self):
        self.rows[:] = [item for item in self.rows if item["gate"] != "VAL-6"]
        self.assertRaises(ValueError, self.validate)

    def test_duplicate_task(self):
        self.rows.append(self.rows[0])
        self.assertRaises(ValueError, self.validate)

    def test_missing_proof(self):
        self.verified["source"] = "missing.log"
        self.assertRaises(ValueError, self.validate)

    def test_stale_proof(self):
        self.verified["verified_revision"] = "a" * 40
        self.assertRaises(ValueError, self.validate)

    def test_failed_run(self):
        run = next(v for v in self.receipts["logs"].values() if v["name"] == self.verified["source"])
        run["results"].append("test result: FAILED")
        self.assertRaises(ValueError, self.validate)

    def test_task_completion_never_awards_points(self):
        before = [line.split("|")[2:4] for line in track.board(*self.data) if line.startswith("|[")]
        for item in self.rows:
            item.update(state="verified", source=self.verified["source"],
                        verified_revision=self.ledger["revision"])
        after = [line.split("|")[2:4] for line in track.board(*self.data) if line.startswith("|[")]
        self.assertEqual(len(before), len(self.gates))
        self.assertEqual(before, after)
