"""Public quotes, route selection and hard budget boundaries."""

import unittest
from acq_bbk import escalate, reopen
from acq_real import preflight, plan


class Quotes(unittest.TestCase):
    def test_selective_compute(self):
        self.assertFalse(escalate([]))
        self.assertFalse(escalate([0.95]))
        self.assertFalse(escalate([0.97, 0.05]))
        self.assertTrue(escalate([0.63, 0.64]))
        self.assertFalse(escalate([0.63, 0.64], cpu_ms=20))

    def test_future_evidence(self):
        self.assertTrue(reopen([], True))
        self.assertFalse(reopen([], False))
        self.assertTrue(reopen([0.05], False))
        self.assertFalse(reopen([0.05] * 8, False))
        self.assertTrue(reopen([0.05] * 8, True))

    def test_price_and_cap(self):
        self.assertEqual(plan("seattle_proxy", 1461, "priced"), "direct")
        self.assertEqual(plan("seattle_proxy", 1461, "cap75"), "seattle_blind")
        self.assertEqual(preflight(100, 300, 375, 0.02), "proxy")
        self.assertEqual(preflight(100, 0, 75), "unchanged")
        for bad in (-1, float("inf"), float("nan")):
            with self.assertRaises(ValueError):
                preflight(100, 300, 375, bad)
