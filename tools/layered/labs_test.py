"""Offline boundaries for Kingdoms and Infil. Run with unittest."""
from dataclasses import replace
import unittest

import numpy as np
import torch

import labs


class Labs(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(1)
        torch.manual_seed(23)
        cls.policy = labs.Investigator().eval()
        cls.train = labs.cases("train", 511, 1)
        cls.test = labs.cases("heldout", 512, 1)

    def test_supervision_rejects_heldout(self):
        with self.assertRaisesRegex(ValueError, "training scenarios only"):
            labs.collect(self.test, 1)

    def test_causal_replay(self):
        x, legal, adjacency, prev, *_ = labs.collect(self.train, 2)
        _, full, _ = self.policy.perceive(x, legal, adjacency, prev)
        state = None
        for i in range(labs.HORIZON):
            args = (v[:, i:i + 1] for v in (x, legal, adjacency, prev))
            _, online, state = self.policy.perceive(*args, state)
            torch.testing.assert_close(online, full[:, i:i + 1])

    def test_legal_gate_and_evidence(self):
        for s in self.test:
            row = labs.run(s, "layered", self.policy, None)
            episode = s.new_episode()
            for receipt in row["receipts"]:
                result = episode.step(receipt["action"])
                self.assertEqual((result.hit, result.work), (receipt["hit"], receipt["work"]))
            self.assertTrue(episode.done)
            self.assertEqual(labs.utility(episode.metrics()), row["utility"])
            self.assertLessEqual(row["work"], s.budget)

    def test_first_decision_cannot_see_truth_or_pending_data(self):
        s = next(s for s in self.test if s.domain == "infil")
        items = tuple(replace(i, target=not i.target, cues=(0.,)*8 if i.arrival else i.cues)
                      for i in s._items)
        altered = replace(s, _items=items)
        first = lambda case: labs.run(case, "layered", self.policy, None)["receipts"][0]
        self.assertEqual(first(s)["action"], first(altered)["action"])

    def test_group_graph_has_no_self_edges_or_special_edges(self):
        candidates = self.test[0].new_episode().observe()
        _, _, adj, _ = labs.frame(candidates, np.zeros(18))
        self.assertFalse(adj.diagonal().any() or adj[labs.WAIT:].any())
        self.assertTrue(adj.any())
        for c in candidates:
            for d in candidates:
                if c.group != d.group:
                    self.assertFalse(adj[c.action_id, d.action_id])


if __name__ == "__main__":
    unittest.main()
