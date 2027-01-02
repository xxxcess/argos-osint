"""Temporal support guard controls and pinned source parity."""

import copy
import gzip
import json
import unittest
from collections import Counter
from unittest.mock import patch

from readiness import fixture_support, qualified, split_support
from studio import read


class ReadinessTest(unittest.TestCase):
    def test_partition_requirements(self):
        self.assertTrue(qualified(((22, 2), (2, 6), (3, 5))))
        for k in range(3):
            for missing in (0, 1):
                counts = [(12, 12), (4, 4), (4, 4)]
                counts[k] = (30, missing)
                self.assertFalse(qualified(counts))
                counts[k] = (missing, 30)
                self.assertFalse(qualified(counts))
            counts = [(12, 12), (4, 4), (4, 4)]
            counts[k] = (21, 2) if k == 0 else (5, 2)
            self.assertFalse(qualified(counts))
        for value in (
            None,
            (),
            [True],
            ((22, 2), (2, 6), (5, 3.5)),
            ((22, 2), (2, 6), (5, "3")),
        ):
            self.assertFalse(qualified(value))

    def test_order_changes_support_at_fixed_global_counts(self):
        mixed = ["a", "b"] * 20
        normal = list(enumerate(mixed))
        self.assertEqual(split_support(normal[::-1]), ((12, 12), (4, 4), (4, 4)))
        self.assertTrue(qualified(split_support(normal)))
        for start, end in ((24, 32), (32, 40)):
            skew = mixed[:]
            skew[:8] = ["b"] * 8
            skew[start:end] = ["a"] * 8
            self.assertEqual(Counter(skew), Counter(mixed))
            self.assertFalse(qualified(split_support(list(enumerate(skew)))))

    def test_ambiguous_or_incomplete_rows(self):
        normal = list(enumerate(["a", "b"] * 20))
        for k in (24, 32):
            rows = normal[:]
            rows[k] = (k - 1, "a")
            self.assertIsNone(split_support(rows))
        for bad in ((None, "a"), (1, None), (1, "  "), (1, "third"), None):
            self.assertIsNone(split_support([*normal, bad]))
        self.assertIsNone(split_support(list(enumerate(["a"] * 40))))
        self.assertIsNone(split_support(list(enumerate(["1", "2"] * 20))))

    def test_frozen_counts_against_source_by_seed(self):
        # Independent test oracle only. Inference receives the observations alone.
        seen = 0
        for case in map(
            json.loads, gzip.decompress(read("complete.jsonl.gz")).splitlines()
        ):
            obs = case["observations"]
            if not any(
                t["lens"] == "model_readiness" and t["eligible"]
                for t in obs[-1]["candidate_sets"]
            ):
                continue
            seed = int(case["fixture_id"].rsplit("-", 1)[1])
            n = 60 + seed % 25
            # Reference source's sequence is index + seed % 19, strictly increasing.
            labels = [
                "clear" if seq % 2 == 0 else "late"
                for seq in range(seed % 19, seed % 19 + n)
            ]
            a, b = n * 3 // 5, n * 4 // 5
            if case["variant"] == "missing-holdout-class":
                labels[b:] = ["clear"] * (n - b)
            expected = tuple(
                (p.count("clear"), p.count("late"))
                for p in (labels[:a], labels[a:b], labels[b:])
            )
            self.assertEqual(fixture_support(obs), expected)
            seen += 1
        self.assertEqual(seen, 96)

    def test_reject_missing_ambiguous_and_inconsistent_prefixes(self):
        rows = map(json.loads, gzip.decompress(read("complete.jsonl.gz")).splitlines())
        obs = next(
            c["observations"] for c in rows if c["variant"] == "held-out-baseline"
        )
        self.assertTrue(qualified(fixture_support(obs)))
        with patch("readiness._matches_prefix", return_value=True):
            self.assertIsNone(fixture_support(obs))
        for invalid in (None, [], [{}], obs[1:]):
            self.assertIsNone(fixture_support(invalid))
        for i in range(3):
            changed = copy.deepcopy(obs)
            changed[i]["series"][0][1] += 0.01
            self.assertIsNone(fixture_support(changed))
            changed = copy.deepcopy(obs)
            changed[i]["nodes"][7][5] = float("nan")
            self.assertIsNone(fixture_support(changed))
