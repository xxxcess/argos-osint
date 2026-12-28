"""Check causal state, margins, exact fast dispatch, safeguards and isolation."""
import unittest
from unittest.mock import patch

import numpy as np

from reorg_online import compile_actor, verify
from reorg_pilot import BINS, Session, SWITCH, select, train_table
from routing import Routed
from topology_tests import core, weights


class ReorgTests(unittest.TestCase):
    def setUp(self):
        self.values = np.zeros((BINS, 3))
        self.values[::3, 1] = .06
        self.values[1::3, 2] = .09

    def test_dwell_change_and_ablation(self):
        prev = np.zeros(3, int)
        old = prev, np.array([1, 2, 3]), np.array([9, 1, 2])
        bucket = np.ones(3, int)
        np.testing.assert_equal(select(self.values, bucket, old, "opening"), prev)
        np.testing.assert_equal(select(self.values, bucket, old, "rescore"), [2, 2, 2])
        np.testing.assert_equal(select(self.values, bucket, old, "reorganize"), [0, 0, 2])
        np.testing.assert_equal(prev, [0, 0, 0])

    def test_threshold_is_strict(self):
        old = np.array([0]), np.array([0]), np.array([2])
        self.values[1, 2] = SWITCH[2]
        self.assertEqual(select(self.values, np.array([1]), old, "reorganize")[0], 0)

    def test_constant_local_table_eliminates_monitor(self):
        for task in ("workstation", "vigil"):
            actor = compile_actor(task, weights(task), self.values*0, 0., "reorganize")
            self.assertIs(type(actor), Routed)
            self.assertEqual(actor.mode, "light" if task == "vigil" else "selective")

    def test_online_and_batch_agree(self):
        for task in ("workstation", "vigil"):
            params = weights(task)
            for mode in ("opening", "rescore", "reorganize"):
                actor = Session(task, params, self.values, .25, mode)
                online = compile_actor(task, params, self.values, .25, mode)
                verify(core, task, actor, online, .2 if actor.vigil else None)

    def test_no_test_labels(self):
        env = core.make("workstation", 148, 24, True)
        actor = Session("workstation", weights("workstation"), self.values, None, "reorganize")
        with patch.object(core, "make", return_value=env):
            with self.assertRaises(ValueError):
                train_table(core, "workstation", 31, actor)

    def test_safety_check_cannot_overwrite_plan(self):
        task = "workstation"
        w = weights(task)
        w["studio_margins"][:] = np.inf
        actor = Session(task, w, self.values*0, None, "reorganize")
        x, mask = core.make(task, 77, 12, True).reset()
        mask[-1, :-1] = False
        state = None
        for _ in range(4):
            q, state = actor(x, mask, state)
            self.assertTrue((q[~mask] < -1e8).all())
            self.assertTrue((state[1][0] == 0).all())
        self.assertEqual(actor.counts()["overrides"], 44)
        self.assertEqual(actor.counts()["switches"], 0)
        self.assertEqual(actor.counts()["routes"]["dense"], 44)

    def test_hub_stop_rechecked_once(self):
        table = self.values*0
        table[:, 1] = 1.
        actor = Session("workstation", weights("workstation"), table, None, "reorganize")
        x, m = core.make("workstation", 181, 3, True).reset()
        q = np.zeros(m.shape)
        q[:, 0] = 2.
        sparse = np.zeros(m.shape)
        sparse[:, 10] = 10.
        z = np.zeros((len(x), 5, 16))
        with patch.object(actor, "direct", return_value=(z, z, None, q)), patch.object(
                actor, "hub", return_value=sparse), patch.object(
                actor, "refine", return_value=0*sparse) as full:
            out, state = actor(x, m, None)
        self.assertEqual(full.call_count, 1)
        self.assertTrue((state[1][0] == 1).all())
        self.assertTrue((out.argmax(1) == 0).all())
        self.assertEqual(actor.counts()["overrides"], 3)


if __name__ == "__main__":
    unittest.main()
