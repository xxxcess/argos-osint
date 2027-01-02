"""Decision replay consistency checks, including same-observation controls."""
from copy import deepcopy
import unittest

import numpy as np
import torch

from compare import decide
from intention import adjusted, describe, replace_observation, suppress
from routing import DualExit
from topology_pilot import Topology


class IntentionTests(unittest.TestCase):
    def test_cutoff_and_illegal_leaders(self):
        raw = np.array([[0., 10., 1.], [0., 2., 0.], [0., 0., 1.5]], dtype=np.float32)
        mask = np.ones_like(raw, dtype=bool)
        mask[0, 1] = False
        before = raw.copy()
        signed = adjusted(raw, mask, 1.)
        np.testing.assert_array_equal(signed.argmax(1), decide(raw, mask, 1.))
        np.testing.assert_array_equal(signed.argmax(1), [0, 1, 2])
        np.testing.assert_array_equal(before, raw)

    def test_channel_isolation(self):
        x = np.arange(26).reshape(2, 13)
        previous = x + 100
        alt = replace_observation(True, x, previous, 1)
        np.testing.assert_array_equal(np.flatnonzero(x[0] != alt[0]), [1, 3, 5, 7, 9, 11])
        np.testing.assert_array_equal(alt[:, 1:12:2], previous[:, 1:12:2])
        self.assertFalse(np.shares_memory(alt, x))

    def test_sample_isolation(self):
        x = np.zeros((2, 40))
        x[0, 16] = 1
        x[:, 8:10] = [1., .2]
        alt = replace_observation(False, x, None, 4)
        np.testing.assert_array_equal(alt[0, 10:12], x[0, 8:10])
        np.testing.assert_array_equal(alt[1], x[1])
        np.testing.assert_array_equal(x[:, 10:12], 0)

    def test_sender_orientation_and_no_side_effects(self):
        torch.manual_seed(5)
        w = {k: v.detach().numpy() for k, v in DualExit("vigil").named_parameters()}
        actor = Topology("vigil", w)
        mask = np.ones((3, 5), bool)
        z, h, _, early = actor.direct(np.ones((3, 13), np.float32), mask, None)
        clean = early + actor.refine(z, h)
        muted = suppress(actor, z, h, early, mask, 1)
        np.testing.assert_array_equal(clean[:, 3:], muted[:, 3:])
        self.assertGreater(np.abs(clean[:, 1:3]-muted[:, 1:3]).max(), 0)
        np.testing.assert_array_equal(clean, early+actor.refine(z, h))
        np.testing.assert_array_equal(actor.edges, [[0, 1], [1, 0]])

    def test_stale_story_rejected(self):
        row = dict(task="Vigil", ids=[0, 4], winner=4, before=[3, 2], after=[3, 4],
                   session=627, tick=11, trials=[dict(name="destination novelty",
                   previous=.5, current=.8, winner=0, scores=[3., 2.])])
        self.assertEqual(describe(row)["alternative"], [3., 2.])
        for key, value in (("winner", 4), ("current", .1)):
            bad = deepcopy(row)
            bad["trials"][0][key] = value
            with self.assertRaises(AssertionError):
                describe(bad)


if __name__ == "__main__":
    unittest.main()
