"""Legal matching, causal isolation and replay tests for conditional lab topologies."""
from dataclasses import replace
import unittest

import numpy as np
import torch
from torch import nn

import labs
from parallel_labs import fingerprint
from topology_labs import Conditional, fit_selector, geometry, select


class TopologyLabs(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(1)
        torch.manual_seed(414)
        cls.model = labs.Investigator().eval()
        cls.local = nn.Linear(labs.FEATURE_DIM + labs.WIDTH, 1).eval()
        cls.test = labs.cases("heldout", 99166, 1)
        cls.training = labs.cases("train", 99167, 1)
        cls.weights = fit_selector(cls.training, cls.model, 17)

    def inputs(self):
        probes = self.test[0].new_episode().observe()
        prev = np.zeros(labs.FEATURE_DIM + 2, np.float32)
        return tuple(torch.from_numpy(v)[None, None] for v in labs.frame(probes, prev))

    def test_refuse_holdout_training(self):
        with self.assertRaisesRegex(ValueError, "training scenarios"):
            fit_selector(self.test, self.model, 12)

    def test_nearest_excludes_illegal_and_uses_stable_ties(self):
        x, _, adj, _ = self.inputs()
        adj.fill_(False)
        adj[..., 1, 2:5] = True
        x.zero_()
        x[..., 2, 0] = 1
        degree, nearest, _ = geometry(x, adj)
        self.assertEqual(degree[..., 1].item(), 3)
        self.assertEqual(nearest.sum().item(), 1)
        self.assertTrue(nearest[..., 1, 3].item())
        self.assertFalse((nearest & ~adj).any())

    def test_force_each_topology_and_no_unsupported_rows(self):
        x, _, adj, _ = self.inputs()
        degree, nearest, _ = geometry(x, adj)
        weights = torch.zeros_like(self.weights)
        for i, expected in enumerate((adj, torch.zeros_like(adj), nearest)):
            weights.zero_()
            if i:
                weights[0, i-1] = 1.
            selected, _, eligible = select(x, adj, weights)
            self.assertTrue(torch.equal(expected, selected))
            self.assertTrue(torch.equal(eligible, degree > 0))
            self.assertFalse(selected[..., labs.WAIT:, :].any())
            self.assertFalse(selected[..., labs.WAIT:].any())

    def test_online_matches_batch_and_masks(self):
        x, legal, adj, *_ = labs.collect(self.training, 18)
        expected, _, _ = select(x, adj, self.weights)
        for j in range(labs.HORIZON):
            picked, _, _ = select(x[:, j], adj[:, j], self.weights)
            self.assertTrue(torch.equal(picked, expected[:, j]))
        self.assertFalse((expected & ~adj).any())
        self.assertFalse((expected & ~legal.unsqueeze(-2)).any())
        self.assertFalse((expected & ~legal.unsqueeze(-1)).any())

    def test_hidden_state_cannot_drive_initial_choice(self):
        s = next(t for t in self.test if t.domain == "infil")
        items = tuple(replace(i, target=not i.target, cues=(0.,)*8 if i.arrival else i.cues)
                      for i in s._items)
        model = Conditional(self.model, self.local, "learned", self.weights)
        def first(case):
            row = labs.run(case, "selective", model, None, np.zeros(12))
            return row["receipts"][0]["action"]
        self.assertEqual(first(s), first(replace(s, _items=items)))

    def test_preserve_parameters_and_replay_outcomes(self):
        digest = fingerprint(self.model)
        for mode in ("nearest", "disconnected", "learned"):
            actor = Conditional(self.model, self.local, mode, self.weights)
            for s in self.test:
                row = labs.run(s, "selective", actor, None, np.zeros(12))
                ep = s.new_episode()
                for receipt in row["receipts"]:
                    result = ep.step(receipt["action"])
                    self.assertEqual(result.hit, receipt["hit"])
                self.assertTrue(ep.done)
                self.assertEqual(row["utility"], labs.utility(ep.metrics()))
        self.assertEqual(fingerprint(self.model), digest)


if __name__ == "__main__":
    unittest.main()
