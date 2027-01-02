"""Unit tests for Vigil evidence correlation models, symmetry, masking, and frozen heads."""

import sys
import unittest
from pathlib import Path

import numpy as np
import torch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import followup
import models
import run as core
import scenarios as s


class VigilCorrelationTests(unittest.TestCase):
    def setUp(self):
        torch.set_num_threads(1)
        torch.use_deterministic_algorithms(True)

    def test_model_smoke_and_delayed_actor_invariants(self):
        counts = models.smoke_test()
        self.assertLess(counts["B"], counts["C"])
        self.assertLess(counts["C"], counts["D"])
        self.assertLess(counts["D"], counts["E"])

    def test_capacity_matching_widths_stay_within_search_bounds(self):
        target = core.parameters("E", core.WIDTH)
        for arm in ("B_match", "C_match", "D_match"):
            width, params = core.configuration(arm)
            self.assertGreaterEqual(width, core.WIDTH)
            self.assertLess(width, 64)
            self.assertLess(abs(params - target) / target, 0.10)

    def test_frozen_aux_heads_preserve_bit_identical_primary_logits(self):
        train_data = core.make("mixed", 100031, 256, False)
        cal_data = core.make("mixed", 550201, 128, False)
        model_d, _ = core.train("D", 31, train_data, epochs=2)
        model_f, meta_f = followup.frozen_heads(model_d, train_data, 31)
        self.assertEqual(meta_f["head_updates"], 6)
        pred_d = core.predict(model_d, cal_data)["logits"]
        pred_f = core.predict(model_f, cal_data)["logits"]
        np.testing.assert_array_equal(pred_d, pred_f)

    def test_deterministic_training_fingerprint(self):
        train_data = core.make("mixed", 100031, 256, False)
        m1, _ = core.train("D", 31, train_data, epochs=2)
        m2, _ = core.train("D", 31, train_data, epochs=2)
        self.assertEqual(core.model_fingerprint(m1), core.model_fingerprint(m2))


if __name__ == "__main__":
    unittest.main()
