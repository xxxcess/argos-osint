"""Offline stress panel contracts for Vigil."""

from collections import Counter
import unittest

from challenge import CONTRACT, STRATA, case, panel, score
from scenarios import ACTIONS, KINDS, eligible, features, record, retained_rows


class ChallengeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = panel()

    def test_kind_flags_and_inclusive_frame_boundaries(self):
        focus = record("request", "sync", 4_000_000)
        for kind in (*KINDS, "unknown"):
            event = record(kind, "sync", focus["at_ms"])
            values = features(event, focus, False)
            self.assertEqual(values[:len(KINDS)], [kind == name for name in KINDS])
            self.assertEqual(values[-5:-3], [0., 0.])
        for age, frame in ((0, 3), (15_000, 3), (15_001, 2), (60_000, 2),
                           (60_001, 1), (600_000, 1), (600_001, 0), (3_600_000, 0)):
            event = record("request", "sync", focus["at_ms"] - age)
            self.assertEqual(list(retained_rows([event, focus])), [(frame, 0, event)])

    def test_support_and_masks(self):
        groups = Counter(row["group"] for row in self.rows)
        self.assertEqual(groups, {**dict.fromkeys(STRATA, 400), CONTRACT: 256})
        for row in self.rows:
            mask = eligible(row["observations"][-1])
            self.assertEqual(sum(mask) == 1, row["group"] == CONTRACT)
            self.assertTrue(all(mask[ACTIONS.index(action)] for action in row["desired"]))

    def test_ambiguous_and_singleton_rows_do_not_inflate_strict_rates(self):
        choices = [row["desired"][-1] for row in self.rows]
        report = score(self.rows, choices)
        self.assertEqual(report["macro"], 1.)
        counts = report["counts"]
        self.assertEqual((counts["review_job"], counts["link_host"]), (300, 300))
        self.assertEqual((counts["ambiguous"], counts["acceptable"]), (300, 300))
        self.assertEqual((counts["wait"], counts["non_wait"]), (1100, 1800))
        self.assertEqual(counts["contract_ok"], 256)
        choices[0] = "baseline"
        report = score(self.rows, choices)
        self.assertEqual(report["unsupported"], 1)
        self.assertEqual(report["counts"]["review_job_ok"], 299)
        with self.assertRaises(ValueError):
            score(self.rows, choices[:-1])

    def test_full_window_label_is_distinct_from_bounded_visibility(self):
        for index, label in enumerate(("link_host", "destination", "destination", "link_host")):
            row = case("retention_chronology", index)
            self.assertEqual(row["desired"], (label,))
            self.assertEqual(row, case("retention_chronology", index))
            if index == 2:
                events = row["observations"]
                self.assertGreater(events[-2]["at_ms"], events[-1]["at_ms"])
                self.assertTrue(all(event["id"] != events[-2]["id"]
                                    for _, _, event in retained_rows(events)))
        report = score(self.rows, [row["desired"][0] for row in self.rows])
        self.assertGreater(report["counts"]["link_host_omitted"], 0)


if __name__ == "__main__":
    unittest.main()
