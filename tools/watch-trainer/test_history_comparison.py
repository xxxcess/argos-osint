"""Vigil matched-memory comparison and causal coverage contracts."""

import unittest

from history_comparison import HISTORY_BYTES, compare, report
from scenarios import record


class HistoryComparisonTests(unittest.TestCase):
    def test_scope_cutoffs_and_attribution_are_preserved_by_every_arm(self):
        scope = ("workstation-a", 4)
        other_owner = ("workstation-b", 4)
        earlier_epoch = ("workstation-a", 3)
        now = 9_000_000
        bound = {"host": "target.invalid", "job_id": "job-a"}
        focus = record("request", "sync", now, id=20, **bound)
        events = [
            (other_owner, record("file", "other-owner", now - 5000, id=1, **bound)),
            (earlier_epoch, record("gap", "earlier session", now - 5000, id=2)),
            (earlier_epoch, record("request", "sync", now - 5000, id=3, **bound)),
            (scope, record("request", "other-tool", now - 4000, id=4, **bound)),
            (scope, record("request", "sync", now - 3000, id=5, host=bound["host"], job_id="job-b")),
            (scope, record("request", "sync", now - 2000, id=6, host=bound["host"])),
            (scope, record("file", "future timestamp", now + 1, id=7, **bound)),
            (scope, record("file", "later arrival", now - 1000, id=21, **bound)),
            (scope, record("file", "expired", now - 3_600_001, id=8, **bound)),
            (scope, record("gap", "socket visibility", now - 500, id=9)),
            (scope, focus),
        ]
        result = compare(events)
        self.assertEqual((result["cutoff_id"], result["cutoff_at_ms"]), (20, now))
        self.assertEqual(result["excluded"], {"scope": 3, "arrival_id": 1, "time": 2})
        for cues in result["arms"].values():
            self.assertEqual(cues, {"host_link": False, "known_job_retry": False, "gaps": 1})

        events[-1:-1] = [
            (scope, record("file", "authorized match", now, id=11, host="TARGET.INVALID.")),
            (scope, record("request", "sync", now, id=12, **bound)),
        ]
        for cues in compare(events)["arms"].values():
            self.assertEqual(cues, {"host_link": True, "known_job_retry": True, "gaps": 1})

    def test_gap_omissions_remain_visible_and_small_budgets_fail_closed(self):
        scope = ("workstation-a", 4)
        events = [(scope, record("gap", "socket visibility", 1000 + i, id=i)) for i in range(1, 21)]
        events.append((scope, record("request", "sync", 3000, id=21, host="target.invalid")))
        result = compare(events)
        self.assertEqual(result["available_cues"]["gaps"], 20)
        self.assertEqual(result["arms"]["current_window"]["gaps"], 8)
        self.assertEqual(result["arms"]["summary"]["gaps"], 16)
        self.assertEqual(result["arms"]["matched_fifo"]["gaps"], 20)
        with self.assertRaisesRegex(ValueError, "byte budget"):
            compare(events, budget_bytes=100)

    def test_matched_fifo_evicts_under_pressure_without_displacing_the_summary_link(self):
        scope = ("workstation-a", 4)
        events = [(scope, record("file", "prior import", 1000, id=1, host="target.invalid"))]
        for i in range(2, 160):
            events.append((scope, record("socket", f"[2001:db8::{i:x}]:443", 1000 + i, id=i,
                                         ip=f"2001:db8::{i:x}")))
        events.append((scope, record("request", "sync", 3000, id=160, host="target.invalid")))
        result = compare(events)
        self.assertTrue(result["available_cues"]["host_link"])
        self.assertFalse(result["arms"]["matched_fifo"]["host_link"])
        self.assertTrue(result["arms"]["summary"]["host_link"])
        self.assertGreater(result["peak_retained_bytes"]["matched_fifo"], HISTORY_BYTES - 4096)
        self.assertLessEqual(result["peak_retained_bytes"]["matched_fifo"], HISTORY_BYTES)
        self.assertLessEqual(result["peak_retained_bytes"]["summary"], HISTORY_BYTES)

    def test_fifo_peak_uses_only_admitted_rows_after_eviction(self):
        scope = ("workstation-a", 1)
        small = record("gap", "brief", 100, id=1)
        oversized = record("gap", "x" * HISTORY_BYTES, 200, id=2)
        focus = record("request", "sync", 300, id=3)
        before = compare([(scope, small), (scope, focus)])
        after = compare([(scope, small), (scope, oversized), (scope, focus)])
        self.assertEqual(after["arms"]["matched_fifo"]["gaps"], 0)
        self.assertEqual(after["peak_retained_bytes"]["matched_fifo"],
                         before["peak_retained_bytes"]["matched_fifo"])

    def test_report_compares_the_frozen_panel_at_the_same_retained_byte_ceiling(self):
        receipt = report()
        self.assertEqual(receipt["panel_sha256"],
                         "98cbde741c729812b125ad07b5a75805cb78e01fde687fb2fdf54ceaaa460871")
        self.assertEqual(receipt["cases"], 400)
        self.assertEqual(receipt["available_cues"]["host_link"], 200)
        self.assertEqual(receipt["arms"]["current_window"]["host_link_omitted"], 125)
        self.assertLessEqual(receipt["arms"]["current_window"]["peak_retained_bytes"], HISTORY_BYTES)
        for arm in ("matched_fifo", "summary"):
            metrics = receipt["arms"][arm]
            self.assertEqual(metrics["host_link_omitted"], 0)
            self.assertEqual(metrics["host_link_unexpected"], 0)
            self.assertLessEqual(metrics["peak_retained_bytes"], HISTORY_BYTES)


if __name__ == "__main__":
    unittest.main()
