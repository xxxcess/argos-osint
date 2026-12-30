"""Regression coverage for cost-sensitive Vigil calibration."""
import unittest

import numpy as np

from challenge import calibrate_cost_sensitive
from scenarios import ACTIONS


class CostCalibrationTests(unittest.TestCase):
    def test_cost_grid_masks_ties_wrong_tools_and_exact_cutoffs(self):
        wait = ACTIONS.index("wait")
        logits = np.zeros((3, len(ACTIONS)))
        logits[:, 2] = 100  # Ineligible even at high confidence.
        masks = np.zeros_like(logits, dtype=bool)
        masks[:, [0, wait]] = True
        masks[1, wait] = False
        masks[1, 1] = True
        truth = np.array([0, 1, wait])
        # Acting at exactly .50 gives one correct, one wrong and one needless
        # inspection. Deferring gives two misses. A tie must favor deferral.
        for dtype in (np.float32, np.float64):
            for miss_weight, expected in ((1.25, .94), (1.26, .50)):
                self.assertEqual(calibrate_cost_sensitive(
                    logits.astype(dtype), masks, truth, miss_weight=miss_weight
                ), expected)
