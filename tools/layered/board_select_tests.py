"""Regression tests for greedy conditional execution and activation accounting."""
import unittest
from unittest.mock import patch

import torch

import board_select
from board_worker import SelectiveHead
from decision_head import DecisionHead


class ExitTests(unittest.TestCase):
    def setUp(self):
        torch.manual_seed(42)
        self.head = DecisionHead('hybrid').eval()
        self.exit = SelectiveHead(self.head)
        self.exit.count = 2
        self.features = torch.zeros(1, 12, 96)
        self.context = torch.zeros(1, 64)

    def test_expensive_evaluation_is_absent_for_safe_margin(self):
        self.features[0, 1, 32] = 1.
        self.context[0, 32] = 120.
        with patch.object(self.head, 'routing', side_effect=AssertionError('unexpected router')):
            self.exit(self.features, self.context)
            self.assertEqual(self.exit.route, 'bounded')
        self.exit.count = 1
        with patch.object(self.head.shared, 'forward', side_effect=AssertionError('unexpected shared')):
            self.exit(self.features, self.context)
            self.assertEqual(self.exit.route, 'sole')

    def test_tie_falls_back_to_original_scorer(self):
        expected = self.head(self.features, self.context)
        with patch.object(self.head, 'routing', wraps=self.head.routing) as route:
            scores = self.exit(self.features, self.context)
            route.assert_called_once()
        self.assertEqual(self.exit.route, 'full')
        torch.testing.assert_close(scores, expected, atol=0, rtol=0)

    def test_bounded_exit_retains_greedy_action(self):
        bounded = 0
        for i in range(128):
            x = torch.randn_like(self.features)
            c = torch.randn_like(self.context) * (i + 1)
            self.exit.count = 2 + i % 11
            temporal = (x[..., 32:64] * c[:, None, 32:]).sum(-1) / 32**.5
            expected = self.head(x, c) + temporal
            actual = self.exit(x, c) + temporal
            n = self.exit.count
            self.assertEqual(int(expected[0, :n].argmax()), int(actual[0, :n].argmax()))
            bounded += self.exit.route == 'bounded'
        self.assertGreater(bounded, 0)

    def test_receipts_require_all_decisions(self):
        with self.assertRaises(ValueError):
            board_select.activations({'sole': 1}, 2)


if __name__ == '__main__':
    unittest.main()
