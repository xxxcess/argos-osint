"""Offline stress panel contracts for Vigil."""

from collections import Counter
import unittest

from challenge import CONTRACT, STRATA, case, panel, score
from scenarios import ACTIONS, eligible, retained_rows


class ChallengeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = panel()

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
