"""Hard reserve invariants and fail-closed input handling."""

from math import ceil
import unittest
import numpy as np
from risk_policy import Risk
from risk_bbk import Protected
from risk_real import stream_take
from resource_policy import Allocator


class RiskTests(unittest.TestCase):
    def setUp(self):
        self.policy = Risk(Allocator(np.zeros(8), 0, False))

    def test_floor_cap_monotone(self):
        for n in range(501):
            slots = [Risk.quota(n, p / 20) for p in range(21)]
            self.assertEqual(slots[0], ceil(n / 10))
            self.assertEqual(slots[-1], ceil(3 * n / 10))
            self.assertEqual(slots, sorted(slots))
        for n, p in ((-1, 0), (2, 1.1), (0, float("nan")), (0.5, 0)):
            with self.assertRaises(ValueError):
                Risk.quota(n, p)

    def test_distinct_and_infeasible(self):
        p = Protected(self.policy)
        queue = [(0, 0, 0), (0, 1, 1), (0, 2, 2)]
        scores = [(0.8, 3, 0), (0.5, 2, 0), None]
        self.assertEqual(p.allocate(queue, scores, 0, 20, 0), (0, 3))
        self.assertEqual(p.allocate(queue, scores, 1, 20, 1), (1, 2))
        with self.assertRaises(ValueError):
            Protected(self.policy).allocate(queue, scores, 0, 21, 0)

    def test_risk_increases_with_unmeasured_exposure(self):
        x = np.full((2, 8), 0.5)
        x[1, 6] = 0
        a, b = self.policy.risk(x)
        self.assertGreater(b, a)
        with self.assertRaises(ValueError):
            self.policy.risk([[float("nan")] * 8])

    def test_future_windows_preserved(self):
        for n in range(1, 12):
            for left in range(n, 4 * n + 1):
                k = stream_take(self.policy, 0.7, left, n)
                self.assertTrue(1 <= k <= 4)
                self.assertTrue(n - 1 <= left - k <= 4 * (n - 1))
        with self.assertRaises(ValueError):
            stream_take(self.policy, 1.0, 2, 3)
