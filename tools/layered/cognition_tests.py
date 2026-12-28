"""Isolation, graph skipping, guards, sparsity and paired comparison checks."""
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

import numpy as np
import torch

from cognition_fast import Quick
from cognition_gate import capture, Observer
from cognition_signatures import counts, encode, read
from cognition_state import collect, observe
from cognition_summary import interval
from routing import DualExit
from topology_pilot import Topology

sys.path.insert(0, str(Path(__file__).resolve().parents[1]/"rl-pilot"))
import train_rl as core


class CognitionTests(unittest.TestCase):
    def setUp(self):
        torch.set_num_threads(1)
        torch.manual_seed(14)
        self.w = self.weights("vigil")
        self.x, self.m = core.make("vigil", 220, 36, True).reset()

    def weights(self, task):
        return {k: v.detach().numpy() for k, v in DualExit(task).named_parameters()}

    def test_mask_and_scalar(self):
        self.m[0, 1:] = False
        self.m[1, 2:] = False
        for threshold in (0., .32, 2.):
            one = Quick(self.w, -2., threshold)
            batch = Quick(self.w, -2., threshold)
            a, h = batch(self.x, self.m, None)
            b, g = map(np.concatenate, zip(*(one(x[None], m[None], None) for x, m in zip(self.x, self.m))))
            self.assertEqual(one.counts(), batch.counts())
            self.assertEqual(one.active, 35)
            self.assertTrue((b[~self.m] < -1.e8).all())
            np.testing.assert_allclose(a, b, atol=2.e-6)
            np.testing.assert_allclose(h, g, atol=2.e-6)

    def test_graph_is_skipped(self):
        actor = Quick(self.w, 1., 2.)
        with patch.object(actor, "refine", side_effect=AssertionError):
            actor(self.x, self.m, None)
            actor(self.x[:1], self.m[:1], None)
            self.assertEqual(actor.selected, 0)

    def test_studio_guard(self):
        w = dict(self.weights("workstation"), studio_margins=np.full(3, np.inf))
        actor = Observer("workstation", w, None, None, None, "ambiguity", 2.)
        x, m = core.make("workstation", 31, 40, True).reset()
        actor(x, m, None)
        self.assertEqual(actor.selected, 40)

    def test_cues_independent(self):
        actor = Topology("vigil", self.w)
        z, h, _, early = actor.direct(self.x, self.m, None)
        forecast = np.zeros((17, 16))
        a = observe(actor, z, h, None, early, 1., forecast)
        z[1:] = h[1:] = early[1:] = 1.
        b = observe(actor, z, h, None, early, 1., forecast)
        np.testing.assert_array_equal(a[0], b[0])

    def test_no_cross_session_next_action(self):
        actor = Topology("vigil", self.w)
        data = collect(core, "vigil", actor, 2., np.zeros((17, 16)), 401, 16, True)
        last = np.r_[np.diff(data["session"]) != 0, True]
        np.testing.assert_array_equal(data["next"] == -1, last)
        np.testing.assert_array_equal(data["next"][~last], np.roll(data["phase"], -1)[~last])

    def test_additive_and_bounded(self):
        x = np.arange(60).reshape(10, 6)
        levels = encode(x, np.quantile(x, np.arange(1, 8)/8, axis=0))
        self.assertEqual((levels.min(), levels.max()), (0, 7))
        y = np.arange(10) % 3
        w = counts(levels[:5], y[:5], 8)+counts(levels[5:], y[5:], 8)
        np.testing.assert_array_equal(w, counts(levels, y, 8))
        self.assertEqual(w.sum(), 60)
        np.testing.assert_allclose(read(levels, w).sum(1), 1.)

    def test_ties_and_interval(self):
        self.assertAlmostEqual(capture(np.arange(50) < 5, np.ones(50)), .2)
        self.assertEqual(interval([2]*5)["low"], 2)
        with self.assertRaises(ValueError):
            interval([1, 2])


if __name__ == "__main__":
    unittest.main()
