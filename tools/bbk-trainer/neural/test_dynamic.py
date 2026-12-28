"""Controls for the reserve and public-input boundary."""

import unittest
from types import SimpleNamespace
import numpy as np
from dyn_bbk import Dynamic, vector
from labs_scenarios import Candidate, WAIT, STOP


class DynamicTests(unittest.TestCase):
    def setUp(self):
        self.model = Dynamic(np.zeros((2, 21)), np.zeros(2), 1)

    def test_no_eval_training(self):
        for fixtures in ([], [SimpleNamespace(split="heldout")]):
            with self.assertRaises(ValueError):
                Dynamic.fit(fixtures, None)

    def test_gain_and_skip(self):
        heap = [(-0.8, 1, 0), (-0.7, 2, 1)]
        cached = [(0.8, 0.8, 0), (0.7, 0.81, 2)]
        self.assertIsNone(self.model.choose(heap, cached))
        cached[1] = (0.7, 0.85, 2)
        self.assertEqual(self.model.choose(heap, cached), (1, 2))
        cached[0] = None
        self.assertIsNone(self.model.choose(heap, cached))

    def test_only_current_probes(self):
        candidates = [Candidate(i, (0.4,) * 16, 0) for i in [1, 2, STOP, WAIT]]
        scores = {1: 0.7, 2: 0.8}
        self.assertEqual(self.model.utilities(candidates, scores), scores)
        self.assertEqual(len(vector(candidates[0], 0.6)), 21)
        self.assertIsNone(self.model.estimate("infil", candidates, [], scores))
        self.assertIsNone(self.model.estimate("infil", candidates, [], {}))
        self.assertEqual(
            self.model.estimate("kingdoms", candidates[:2], [], scores), (0.8, 0.8, 2)
        )

    def test_bonus_clipped(self):
        q = Candidate(1, (0.5,) * 16, 0)
        self.model.bias[:] = [1.0, 3.0]
        self.assertAlmostEqual(self.model.utilities([q], {1: 0.8})[1], 1.35)
