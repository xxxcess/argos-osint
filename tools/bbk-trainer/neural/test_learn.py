"""Pricing and reserve regression tests using small public fixtures."""

import unittest
from types import SimpleNamespace
from tempfile import TemporaryDirectory
from pathlib import Path
import json
import numpy as np
from labs_scenarios import Candidate
from learn_bbk import Router, priority, reserve, features
from learn_drift import stratified, budget
from price_real import pack


def candidate(a, breadth, novelty, persistence):
    return Candidate(
        a,
        (
            0.5,
            0.9,
            0.8,
            breadth,
            novelty,
            persistence,
            0.8,
            0.6,
            1.0,
            0.0,
            0.0,
            1.0,
            0.0,
            0.0,
            0.0,
            0.0,
        ),
        0,
    )


class Routing(unittest.TestCase):
    def test_gain_must_pay_for_cost(self):
        cs = [candidate(1, 0.2, 0.9, 0.3), candidate(2, 0.9, 0.1, 0.8)]
        scores = {1: 0.7, 2: 0.5}
        weights = np.zeros((len(features(cs, scores)), 2))
        weights[0] = [0.02, 5.0]
        router = Router(weights, 10)
        self.assertTrue(router.buy(cs, scores))
        self.assertFalse(router.buy(cs, {1: 0.7}))
        weights[0, 1] = 15.0
        self.assertFalse(router.buy(cs, scores))
        weights[0] = [-0.01, 1.0]
        self.assertFalse(router.buy(cs, scores))
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "weights.json"
            router.save(path)
            np.testing.assert_array_equal(
                json.loads(path.read_text())["weights"], weights
            )

    def test_mixed_splits_rejected(self):
        with self.assertRaises(ValueError):
            Router.fit(
                [SimpleNamespace(split=s) for s in ("train", "heldout")],
                None,
                None,
                None,
            )

    def test_rare_and_persistent(self):
        low = candidate(0, 0.6, 0.1, 0.1)
        sparse = candidate(1, 0.1, 0.8, 0.1)
        drift = candidate(2, 0.8, 0.1, 0.85)
        self.assertLess(priority(low), 0.20)
        for q in (sparse, drift):
            self.assertGreater(priority(q), 0.20)
            self.assertEqual(
                reserve([(0, 0, 0)], [[low, q]], [{0: 0.5, q.action_id: 0.3}]),
                (0, q.action_id),
            )
        self.assertIsNone(reserve([(0, 0, 0)], [[low]], [{0: 0.8}]))
        self.assertIsNone(reserve([], [[drift]], [{2: 0.8}]))

    def test_same_reads_more_time(self):
        source = pack(np.arange(100, dtype=float))
        for rep in range(12):
            rows = [stratified(source, 1, 10, rep, p, 1.0) for p in (75, 100)]
            for r in rows:
                self.assertEqual(r["observations"], 20 + budget(80, rep))
            self.assertGreater(len(rows[1]["payload"]), len(rows[0]["payload"]))
