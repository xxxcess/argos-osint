"""Regression tests for causal inference, legal actions and evidence boundaries."""
import sys
import unittest
from pathlib import Path

import numpy as np
import torch

from compact import actor
from compare import decide
from explain import sentence
from policy import Layered, collect, update
from review import Allocator, episode

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "rl-pilot"))
import train_rl as core


class Tests(unittest.TestCase):
    def setUp(self):
        torch.set_num_threads(1)
        torch.manual_seed(3)

    def test_prefix_and_step_parity(self):
        for task, dim, n in (("vigil", 13, 5), ("workstation", 40, 11)):
            model = Layered(task)
            x = torch.randn(3, 6, dim)
            m = torch.ones(3, 6, n, dtype=torch.bool)
            out, _, _ = model(x, m)
            state = None
            for step in range(6):
                y, state = model.predict(x[:, step].numpy(), m[:, step].numpy(), state)
                np.testing.assert_allclose(y, out[:, step].detach().numpy(), atol=1e-6)
            altered = x.clone()
            altered[:, 3:] *= 9
            torch.testing.assert_close(out[:, :3], model(altered, m)[0][:, :3])

    def test_training_only_and_real_gradient(self):
        for task in ("vigil", "workstation"):
            model = Layered(task)
            with self.assertRaises(ValueError):
                collect(core.make(task, 667, 32, True), model, False)
            data = collect(core.make(task, 667, 32, False), model, False)
            self.assertTrue(data[-1][:, -1].all())
            before = [p.clone() for p in model.parameters()]
            update(model, torch.optim.Adam(model.parameters()), data, True)
            for a, b in zip(before, model.parameters(), strict=True):
                self.assertFalse(torch.equal(a, b))

    def test_compact_parity_on_public_inputs(self):
        for task in ("workstation", "vigil"):
            model = Layered(task)
            fast = actor(task, {k: v.detach().numpy() for k, v in model.named_parameters()})
            env = core.make(task, 82031, 16, True)
            x, mask = env.reset()
            a, b = None, None
            for _ in range(env.horizon):
                out, a = model.predict(x, mask, a)
                compact, b = fast(x, mask, b)
                np.testing.assert_allclose(out, compact, atol=2e-6)
                x, mask, *_ = env.step(mask.argmax(1))

    def test_mask_and_threshold(self):
        q = np.array([[0., 7., 9.], [1., 1., 4.]])
        legal = np.array([[True, True, False], [True, False, False]])
        np.testing.assert_array_equal(decide(q, legal, 7.), [0, 0])
        np.testing.assert_array_equal(decide(q, legal, 6.), [1, 0])
        with self.assertRaises(ValueError):
            decide(q, ~np.ones_like(legal))
        with self.assertRaises(ValueError):
            decide(q * np.nan, legal)

    def test_detail_goes_only_to_inspected_lens(self):
        model = Layered("workstation")
        x = torch.zeros(1, 1, 40)
        x[..., 10:12] = 1.
        x[..., 15] = 1.
        detail = model.nodes(x)[0, 0, :, 2:4]
        self.assertEqual(detail.sum().item(), 2.)
        self.assertEqual(detail[3].sum().item(), 2.)

    def test_guard_preserves_observable_check(self):
        model = Allocator()
        x = torch.zeros(1, 2, 8)
        x[..., 4] = .75
        x[0, 1, 2] = .3
        prior = torch.tensor([[-90., -40.]])
        y = torch.tensor([[False, True]])
        guard = (torch.zeros(1, 2, 7), 0.)
        self.assertEqual(episode(model, x, prior, y, False)[0]["work"], 0)
        row, = episode(model, x, prior, y, False, guard)
        self.assertEqual((row["work"], row["hits"], row["probes"]), (3, 1, 1))

    def test_unverified_narration_rejected(self):
        class Wrong:
            def phrase(self, direction):
                return "<metric> rose from <old> to <new>"
        with self.assertRaises(ValueError):
            sentence(Wrong(), "Recall", .7, .4)
        with self.assertRaises(ValueError):
            sentence(Wrong(), "Recall", .7, float("nan"))
        self.assertEqual(sentence(Wrong(), "Recall", .6, .7), "Recall rose from 60.00% to 70.00%.")


if __name__ == "__main__":
    unittest.main()
