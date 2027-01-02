"""Offline regression tests for the review allocator's conditional execution."""
import unittest
from unittest.mock import Mock

import torch

from review_select import aggregate, cues, fit_gate, replay
from panels import Check, Panel


class ReviewTests(unittest.TestCase):
    def setUp(self):
        # Neither check fits after a choice.
        self.x = [(1., 0., 0., 0., .75, 1., 0., 0.),
                  (1., 0., 1., 0., .75, 1., 0., 0.)]
        self.logits = [[-1., 1., 0.], [-2., 1., 0.]]
        self.open = [1.] + [0.] * (len(cues(self.x, self.logits)) - 1)
        self.closed = [0.] * len(self.open)
        self.policy = Mock(return_value=torch.tensor([[1., 2., 10.]]))

    def run_case(self, weights, inputs=None):
        chosen = []
        def verify(i):
            self.assertFalse(chosen)
            chosen.append(i)
            return i == 1
        result = replay("selective", self.policy, inputs or self.x, self.logits,
                        0., False, verify, weights)
        self.assertEqual(result["actions"], chosen)
        return result

    def test_rejected_route_runs_no_graph_or_memory(self):
        out = self.run_case(self.closed)
        self.assertEqual(out["actions"], [0])
        self.assertEqual(out["graph_calls"], 0)
        self.assertEqual(self.policy.mock_calls, [])

    def test_support_vetoes_learned_stop_and_guard(self):
        out = self.run_case(self.open)
        self.assertEqual((out["actions"], out["work"], out["hits"]), ([1], 3, 1))
        self.assertEqual(out["graph_calls"], self.policy.call_count)

    def test_no_support_allows_deferral_before_graph(self):
        out = self.run_case(self.open, [self.x[0]] * 2)
        self.assertEqual(out["work"], 0)
        self.assertEqual(self.policy.mock_calls, [])

    def test_single_legal_check_bypasses_graph(self):
        row = replay("selective", self.policy, self.x[1:], self.logits[1:], 0., False,
                     lambda i: True, self.open)
        self.assertEqual(row["hits"], 1)
        self.assertEqual(self.policy.mock_calls, [])

    def test_training_responds_to_marginal_utility(self):
        scorer = Mock(return_value=torch.tensor(self.logits))
        for useful, expected in ((1, [1]), (0, [0])):
            train = [Panel("train", "fixture", tuple(Check(c, j == useful)
                                                       for j, c in enumerate(self.x)))]
            gate = fit_gate(train, scorer, self.policy, 0., False)
            self.assertEqual(self.run_case(gate["weights"])["actions"], expected)

    def test_exact_requires_no_false_checks_and_no_misses(self):
        rows = [dict(self.run_case(w), ms=1., available=1) for w in (self.open, self.closed)]
        totals = aggregate(rows)
        self.assertEqual(totals["exact_session"], .5)
        self.assertEqual(totals["activation_rate"], .5)
        self.assertEqual(totals["f1"], .5)


if __name__ == "__main__":
    unittest.main()
