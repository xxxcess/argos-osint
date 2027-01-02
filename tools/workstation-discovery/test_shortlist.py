"""Run via python -m unittest test_shortlist from the experiment directory."""

import csv
import json
import unittest

import numpy as np

from shortlist import ARMS, ROOT, manifest, order


class TestShortlist(unittest.TestCase):
    def test_frozen_design(self):
        self.assertEqual(len(manifest()), 7)

    def test_stable_ties_and_priority(self):
        for method in ARMS:
            n = 1 if method == "single" else 3
            self.assertEqual(order([], [], method), [])
            self.assertEqual(order([True], [], method), [0])
            self.assertEqual(order([True, False], [[0, 1]] * n, method), [0, 1])
            self.assertEqual(order([False, False], [[0.4, 0.4]] * n, method), [0, 1])
            self.assertEqual(order([False, False], [[0.4, np.nan]] * n, method), [0, 1])

    def test_margin_and_consensus(self):
        rec = [True, True, True]
        votes = [[0.3, 0.4, 0.1], [0.2, 0.3, 0.1], [0.2, 0, 0.9]]
        self.assertEqual(order(rec, votes, "unanimous"), [0, 1, 2])
        self.assertEqual(order(rec, votes, "selective"), [1, 0, 2])
        votes[0][1] = 0.399
        self.assertEqual(order(rec, votes, "selective"), [0, 1, 2])
        votes[2] = [0.2, 0.3, 0.1]
        self.assertEqual(order(rec, votes, "unanimous"), [1, 0, 2])

    @unittest.skipUnless(
        (ROOT / "fresh_decisions.csv").is_file(),
        "Run shortlist.py first for the full audit",
    )
    def test_all_recorded_permutations(self):
        for label, n in [("fresh", 126), ("historical", 395)]:
            with (ROOT / f"{label}_decisions.csv").open() as f:
                rows = {
                    (r["source"], int(r["block"]), r["arm"]): json.loads(r["choices"])
                    for r in csv.DictReader(f)
                }
            self.assertEqual(len(rows), len(ARMS) * n)
            count = 0
            with (ROOT / f"{label}_audit.jsonl").open() as f:
                for line in f:
                    item = json.loads(line)
                    src, i, method = item["source"], item["block"], item["method"]
                    ix = order(item["recurring"], item["scores"], method)
                    base = rows[src, i, "cached"]
                    self.assertEqual(sorted(ix), list(range(len(base))))
                    self.assertEqual(ix, item["permutation"])
                    self.assertEqual([base[j] for j in ix], rows[src, i, method])
                    count += 1
            self.assertEqual(count, len(ARMS) * n)
