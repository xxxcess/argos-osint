"""Check causal routing, real conditional execution, and NumPy inference."""
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

import numpy as np
import torch

from routing import DualExit, Routed, features, fit_gate, studio_margins
from policy import collect

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "rl-pilot"))
import train_rl as core


class RoutingTests(unittest.TestCase):
    def setUp(self):
        torch.set_num_threads(1)
        torch.manual_seed(13)

    def weights(self, model):
        return {k: v.detach().numpy() for k, v in model.named_parameters()}

    @torch.no_grad()
    def test_numpy_matches_both_torch_exits_and_keeps_history(self):
        for task in ("workstation", "vigil"):
            model = DualExit(task)
            early, full = [Routed(task, self.weights(model), mode) for mode in ("light", "always")]
            env = core.make(task, 1124, 64, True)
            x, m = env.reset()
            state = h = z = None
            active_steps = 0
            for _ in range(env.horizon):
                active = ~env.done
                np.testing.assert_array_equal(active, m.sum(1) > 1)
                active_steps += int(active.sum())
                a, b, _, state, _ = model.both(torch.tensor(x)[:, None], torch.tensor(m)[:, None], state)
                p, h = early(x, m, h)
                q, z = full(x, m, z)
                np.testing.assert_allclose(a[:, 0].numpy(), p, atol=2.e-6)
                np.testing.assert_allclose(b[:, 0].numpy()[active], q[active], atol=2.e-6)
                np.testing.assert_array_equal(h, z)
                x, m, *_ = env.step(m.argmax(1))
            self.assertEqual(early.counts()["graph_steps"], 0)
            self.assertEqual(full.counts()["graph_steps"], active_steps)

    def test_skips_graph_on_rejected_and_absorbed_rows(self):
        model = DualExit("workstation")
        weights = dict(self.weights(model), gate=np.zeros(20), cut=np.array([.25]))
        weights["gate"][-2] = 1.  # Force a split based on legal action count.
        route = Routed("workstation", weights, "gain")
        x, mask = core.make("workstation", 908, 3, True).reset()
        mask[1, 1:-1] = False
        mask[2, :-1] = False
        with patch.object(route, "refine", wraps=route.refine) as spy:
            q, h = route(x, mask, None)
            self.assertEqual(spy.call_count, 1)
            self.assertEqual(spy.call_args.args[0].shape[0], 1)
            self.assertTrue((q[~mask] < -1e8).all())
            self.assertEqual(route.counts(), dict(active_steps=2, graph_steps=1, activation_rate=.5))
            route.reset_counts()
            route(x[1:], mask[1:], h[1:])
            self.assertEqual(spy.call_count, 1)
            self.assertEqual(route.counts()["active_steps"], 1)

    def test_single_and_batched_gate(self):
        for task in ("workstation", "vigil"):
            model = DualExit(task)
            data = collect(core.make(task, 418, 64, False), model, False)
            params, _ = fit_gate(model, [data])
            weights = {**self.weights(model), **params}
            if task == "workstation":
                weights["studio_margins"] = np.array([.2, .4, np.inf])
            scalar, batch = [Routed(task, weights, "selective") for _ in range(2)]
            x, m = core.make(task, 8088, 64, True).reset()
            expected, _ = batch(x, m, None)
            actual = np.concatenate([scalar(x[i:i+1], m[i:i+1], None)[0] for i in range(len(x))])
            np.testing.assert_allclose(actual, expected, atol=2.e-6)
            self.assertEqual(scalar.counts(), batch.counts())

    def test_studio_routes_early_stop_and_unsupported_decisions(self):
        early = np.zeros((4, 11))
        early[:, 0] = [2., 4., 0., 9.]
        early[2, 10] = 6.
        full = early.copy()
        full[[0, 3], 1] = 12.
        limits, counts = studio_margins(early, full, np.array([True, True, True, False]))
        np.testing.assert_array_equal(limits, [3., np.inf, np.inf])
        self.assertEqual([row["disagreements"] for row in counts], [1, 0, 0])

    def test_studio_full_head_on_tie_or_stop_bypasses_confident_inspection(self):
        model = DualExit("workstation")
        weights = dict(self.weights(model), studio_margins=np.array([1., 1., np.inf]))
        x = np.zeros((4, 40), dtype=np.float32)
        m = np.zeros((4, 11), dtype=bool)
        m[:, -1] = True
        m[:3, 0] = True
        # Confident inspection, inspection exactly on boundary, early STOP, absorbed.
        for single in (False, True):
            actor = Routed("workstation", weights, "selective")
            logits = np.zeros((4, 11), dtype=np.float32)
            logits[:, 0] = [3., 1., -20., 0.]
            with patch.object(actor, "refine", wraps=actor.refine) as refine:
                for idx in (np.split(np.arange(4), 4) if single else [np.arange(4)]):
                    with patch.object(actor, "order", side_effect=[logits[idx].copy(),
                                                                  np.zeros((len(idx) if single else 2, 11))]):
                        actor(x[idx], m[idx], None)
                self.assertEqual(sum(call.args[0].shape[0] for call in refine.call_args_list), 2)
                self.assertEqual(actor.counts()["active_steps"], 3)

    def test_gate_inputs_use_top_two_legal_scores(self):
        mask = np.array([[True, False, True]])
        x = features(np.array([[.5, -1.e9, 2.5]]), mask, np.zeros((1, 16)))
        np.testing.assert_allclose(x[0, -4:], [.25, .0625, 2/3, 1.])

    def test_gate_fit_rejects_no_active_decisions(self):
        model = DualExit("vigil")
        data = collect(core.make("vigil", 723, 16, False), model, False)
        data[6].zero_()
        with self.assertRaises(ValueError):
            fit_gate(model, [data])


if __name__ == "__main__":
    unittest.main()
