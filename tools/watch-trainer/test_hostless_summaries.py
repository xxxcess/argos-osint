"""Keep the hostless relational shortcut causal and separate from control features."""

import unittest

from development import scaled_count, summaries
from scenarios import record


class HostlessSummariesTest(unittest.TestCase):
    def test_only_retained_gaps_contribute_without_a_focus_host(self):
        events = [record("gap", "old", 1, id=1),
                  record("gap", "recent", 3_999_999, id=2),
                  record("request", "fetch", 3_999_999, id=3, host="other.invalid"),
                  record("file", "report", 3_999_999, id=4, host="other.invalid"),
                  record("gap", "future", 4_000_001, id=5),
                  record("gap", "late", 3_999_999, id=7),
                  record("request", "fetch", 4_000_000, id=6)]
        for host in (None, ""):
            events[-1]["host"] = host
            self.assertEqual(summaries(events, "relational"), [0.] * 7 + [scaled_count(1)])
            self.assertEqual(summaries(events, "capacity_control")[0], scaled_count(3))
        events[-1]["host"] = "other.invalid"
        self.assertEqual(summaries(events, "relational")[0], scaled_count(1))
        self.assertEqual(summaries(events, "relational")[4], scaled_count(1))

    def test_recent_gap_evicted_from_full_bucket(self):
        events = [record("gap", "evicted", 100, id=1)]
        events.extend(record("file", "fixture", 110, id=i) for i in range(2, 10))
        events.append(record("socket", "focus", 120, id=10))
        self.assertEqual(summaries(events, "relational"), [0.] * 8)
