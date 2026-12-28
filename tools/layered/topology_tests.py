"""Causal cues, protected exits, legal actions, matched routes and graph controls."""
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

import numpy as np
import torch

from routing import DualExit
from topology_pilot import Topology, train_router
from topology_transfer import Bank, BANK, adjacency
from topology_bundled import fields

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "rl-pilot"))
import train_rl as core


def weights(task):
    torch.manual_seed(12)
    w = {k: v.detach().numpy() for k, v in DualExit(task).named_parameters()}
    return dict(w, studio_margins=np.array([.05, .05, np.inf]))


class RoutingTests(unittest.TestCase):
    def test_batch_online_and_legality(self):
        rng = np.random.default_rng(19)
        for task in ("workstation", "vigil"):
            w = weights(task)
            x, m = core.make(task, 121, 24, True).reset()
            m[-1, :] = False
            m[-1, -1] = True
            for cls, gate in ((Topology, rng.normal(size=(20, 3))),
                              (Bank, rng.normal(size=(7, len(BANK))))):
                a, b = cls(task, w, gate), cls(task, w, gate)
                expected, _ = a(x, m, None)
                actual = np.concatenate([b(x[i:i+1], m[i:i+1], None)[0] for i in range(len(x))])
                np.testing.assert_allclose(actual, expected, atol=2.e-6)
                self.assertEqual(a.counts(), b.counts())
                self.assertTrue((actual[~m] < -1e8).all())

    def test_sparse_exit_skips_full_graph(self):
        a = Topology("vigil", weights("vigil"), np.zeros((20, 3)))
        x, m = core.make("vigil", 110, 9, True).reset()
        with patch.object(a, "refine", side_effect=AssertionError), patch.object(
                a, "hub", side_effect=AssertionError):
            a(x, m, None)
        self.assertEqual(a.counts()["directed_messages"], 0)

    def test_sparse_stop_falls_back(self):
        a = Topology("workstation", weights("workstation"))
        x, m = core.make("workstation", 119, 4, True).reset()
        early = np.full(m.shape, -2.)
        early[:, 0] = 1.
        sparse = np.zeros_like(early)
        sparse[:, 10] = 8.
        z = np.zeros((len(m), 5, 16))
        with patch.object(a, "direct", return_value=(z, z, None, early)), patch.object(
                a, "hub", return_value=sparse), patch.object(a, "refine", return_value=0*sparse):
            q, _ = a(x, m, None)
        self.assertTrue((q.argmax(1) == 0).all())
        self.assertEqual(a.counts()["routes"], [0, 0, 4])

    def test_two_nodes_and_no_loops(self):
        for n in (2, 5):
            h = np.ones((4, n, 16))
            for name in ("nearest", "ring", "hub_nearest"):
                self.assertFalse(adjacency(h, name).diagonal(axis1=-2, axis2=-1).any())
            if n == 2:
                for name in ("nearest", "ring"):
                    np.testing.assert_equal(adjacency(h, name)[0], 1-np.eye(n))

    def test_never_fit_with_test_rows(self):
        with patch.object(core, "make", return_value=core.make("vigil", 131, 8, True)):
            with self.assertRaises(ValueError):
                train_router(core, "vigil", 31, None)

    def test_admission_lock(self):
        for mode in (0, 1, 2, "learned"):
            self.assertIsNone(fields([], mode)[0])
            self.assertEqual(fields([dict(score=.5, candidate_id=7)], mode)[0], 7)


if __name__ == "__main__":
    unittest.main()
