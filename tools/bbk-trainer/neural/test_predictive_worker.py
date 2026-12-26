import unittest

from predictive_worker import rerank


class MovementRerankingTests(unittest.TestCase):
    def test_no_supported_greedy_branch_preserves_decision(self):
        self.assertEqual(rerank([-0.2, -0.5], {1: 1.0}, 0), 0)

    def test_continuation_can_change_close_movement_choice(self):
        self.assertEqual(rerank([-0.6, -0.7], {0: 0.0, 1: 1.0}, 0), 1)

    def test_bonus_is_bounded(self):
        self.assertEqual(rerank([-0.1, -0.6], {0: 0.0, 1: 1.0}, 0), 0)

    def test_tie_preserves_greedy(self):
        self.assertEqual(rerank([-0.5, -0.5], {0: 0.5, 1: 0.5}, 1), 1)

    def test_nonfinite_mass_is_rejected(self):
        with self.assertRaises(ValueError):
            rerank([-0.1], {0: float("nan")}, 0)
