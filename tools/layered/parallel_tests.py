"""Check legal readouts, within-session memory and paired controls."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import sys
import unittest

import numpy as np
import torch

from parallel_pilot import Parallel
from primitives import combine
from routing import DualExit, Routed

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "rl-pilot"))
import train_rl as core


class ParallelTests(unittest.TestCase):
    def test_forced_choice_and_illegal_padding(self):
        d = combine([10, np.nan], [2, 20], [True, False])
        self.assertEqual(d.local_weight, .5)
        np.testing.assert_array_equal(d.scores, [6, -np.inf])
        self.assertEqual(combine([3], [1], [True]).scores.item(), 2)

    def test_rejects_invalid_predictions(self):
        for values in (([], [], []), ([0], [1], [False]),
                       ([0], [1, 2], [True]), ([0], [np.nan], [True])):
            with self.assertRaises(ValueError):
                combine(*values)

    def test_path_symmetry_and_batch_isolation(self):
        a = np.array([[10, -3, 5], [1, 1, 0]])
        b = np.array([[1, 3, 1], [0, -10, 100]])
        m = np.array([[True, True, False], [True, True, True]])
        d = combine(a, b, m)
        np.testing.assert_allclose(d.scores, combine(b, a, m).scores, atol=1e-5)
        self.assertGreater(d.local_weight[0], .5)
        self.assertLess(d.local_weight[1], .5)
        for i in range(2):
            np.testing.assert_allclose(combine(a[i], b[i], m[i]).scores, d.scores[i])
            self.assertTrue(.19999 <= d.local_weight[i] <= .80001)

    def test_shared_state_and_independent_readouts(self):
        torch.set_num_threads(1)
        torch.manual_seed(17)
        for task in ("workstation", "vigil"):
            weights = {k: p.detach().numpy() for k, p in DualExit(task).named_parameters()}
            direct = Routed(task, weights, "light")
            full = Routed(task, weights, "always")
            candidate = Parallel(task, weights, "parallel")
            executor = ThreadPoolExecutor(max_workers=1)
            self.addCleanup(executor.shutdown)
            threaded = Parallel(task, weights, "parallel", executor=executor)
            reset = Parallel(task, weights, "reset")
            env = core.make(task, 93, 12, True)
            x, mask = env.reset()
            state = None
            for _ in range(env.horizon):
                a, ha = direct(x, mask, state)
                b, hb = full(x, mask, state)
                scores, h = candidate(x, mask, state)
                scheduled, history = threaded(x, mask, state)
                np.testing.assert_array_equal(scheduled, scores)
                np.testing.assert_array_equal(history, h)
                np.testing.assert_array_equal(h, ha)
                np.testing.assert_array_equal(h, hb)
                np.testing.assert_allclose(scores[mask], combine(a, b, mask).scores[mask])
                np.testing.assert_allclose(reset(x, mask, state)[1], direct(x, mask, None)[1])
                state = h
                x, mask, *_ = env.step(scores.argmax(1))
            self.assertEqual(candidate.counts()["graph_steps"], full.counts()["graph_steps"])


if __name__ == "__main__":
    unittest.main()
