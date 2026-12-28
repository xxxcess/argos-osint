"""Check state, legal masks and evidence boundaries of the lab adapter."""
import unittest

import numpy as np
import torch
from torch import nn

import labs
from parallel_labs import NEW, Parallel, fingerprint, fit_local, observations


class ParallelLabs(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(1)
        torch.manual_seed(211)
        cls.model = labs.Investigator().eval()
        cls.local = nn.Linear(labs.FEATURE_DIM + labs.WIDTH, 1).eval()
        cls.test = labs.cases("heldout", 92531, 1)

    def inputs(self):
        cs = self.test[0].new_episode().observe()
        prev = np.zeros(labs.FEATURE_DIM + 2, np.float32)
        return tuple(torch.from_numpy(v)[None, None] for v in labs.frame(cs, prev))

    def test_refuse_holdout_training(self):
        with self.assertRaisesRegex(ValueError, "training scenarios"):
            fit_local(self.test, self.model, 11)

    def test_locality_and_receipt_continuity(self):
        x, legal, adj, prev = self.inputs()
        head = Parallel(self.model, self.local, "local")
        _, a, state = head.perceive(x, legal, adj, prev)
        changed = x.clone()
        changed[..., 1, :] += 1
        _, b, _ = head.perceive(changed, legal, ~adj, prev)
        # The same receipt and candidate produce identical local estimates
        # even after changing all edges and one other candidate.
        torch.testing.assert_close(a[..., 0], b[..., 0])
        second = prev + .5
        _, z, state2 = head.perceive(x, legal, adj, second, state)
        history, expected = self.model.memory(torch.cat((prev, second), dim=1))
        torch.testing.assert_close(state2, expected)
        direct = self.local(observations(x, history[:, -1:])).squeeze(-1)
        mask = legal[..., :labs.WAIT]
        torch.testing.assert_close(z[..., :labs.WAIT][mask], direct[mask])

    def test_terminal_actions_and_weights(self):
        x, legal, adj, prev = self.inputs()
        adapter = Parallel(self.model, self.local, "parallel")
        for count in (0, 1, 2):
            legal[..., :labs.WAIT] = False
            legal[..., :count] = True
            _, original, state = self.model.perceive(x, legal, adj, prev)
            _, mixed, state2 = adapter.perceive(x, legal, adj, prev)
            torch.testing.assert_close(original[..., labs.WAIT:], mixed[..., labs.WAIT:])
            torch.testing.assert_close(original[~legal], mixed[~legal])
            torch.testing.assert_close(state, state2)
            self.assertTrue(mixed.isfinite().all())
        self.assertEqual(len(adapter.weights), 2)
        self.assertEqual(adapter.weights[0], .5)
        self.assertLessEqual(abs(adapter.weights[1]-.5), .300001)

    def test_budget_and_verified_receipts(self):
        before = fingerprint(self.model)
        for arm in NEW:
            model = Parallel(self.model, self.local, arm)
            for s in self.test:
                row = labs.run(s, "selective", model, None, np.zeros(12))
                ep = s.new_episode()
                for r in row["receipts"]:
                    result = ep.step(r["action"])
                    self.assertEqual(result.hit, r["hit"])
                self.assertTrue(ep.done)
                self.assertLessEqual(row["work"], s.budget)
                self.assertEqual(row["utility"], labs.utility(ep.metrics()))
        self.assertEqual(fingerprint(self.model), before)


if __name__ == "__main__":
    unittest.main()
