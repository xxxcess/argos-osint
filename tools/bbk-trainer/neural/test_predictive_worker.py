import math
import random
import unittest

try:
    import torch
except ModuleNotFoundError:
    torch = None

from predictive_worker import (
    BONUS,
    contenders,
    continuation_value,
    evaluated_indices,
    normalized_root_log_probabilities,
    rerank,
)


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

    def test_exact_branch_and_bound_prunes_unreachable_branches(self):
        # Greedy leads by more than BONUS -> zero branches need evaluation.
        self.assertEqual(contenders([-0.1, -0.6, -1.2], [0, 1, 2], 0, bonus=BONUS), [])
        # Branch 1 is within BONUS, branch 2 is unreachable -> evaluate only [0, 1].
        self.assertEqual(contenders([-0.4, -0.6, -1.2], [0, 1, 2], 0, bonus=BONUS), [0, 1])
        # Non-move greedy -> zero evaluations.
        self.assertEqual(contenders([-0.1, -0.2], [1], 0, bonus=BONUS), [])

    def test_exact_pruning_matches_exhaustive_new_scoring(self):
        rng = random.Random(637)
        for _ in range(10000):
            logits = [rng.uniform(-8.0, 4.0) for _ in range(8)]
            greedy = max(range(len(logits)), key=logits.__getitem__)
            branches = [greedy, *rng.sample([i for i in range(8) if i != greedy], 3)]
            values = {i: rng.random() for i in branches}
            exhaustive = evaluated_indices(logits, branches, greedy, "new-exhaustive")
            pruned = evaluated_indices(logits, branches, greedy, "new-pruned")
            self.assertEqual(exhaustive, branches)
            self.assertEqual(rerank(logits, {i: values[i] for i in pruned}, greedy),
                             rerank(logits, values, greedy))

    def test_pruning_matches_exhaustive_at_floating_point_boundary(self):
        # The subtraction-based bound can round differently than the score.
        for greedy_lp in (-100., -2., -.1, 0., 1., 100.):
            edge = greedy_lp - BONUS
            for other_lp in (math.nextafter(edge, -math.inf), edge, math.nextafter(edge, math.inf)):
                logits = [greedy_lp, other_lp]
                for greedy_mass in (0., 0.5, 1.):
                    for other_mass in (0., 0.5, 1.):
                        values = {0: greedy_mass, 1: other_mass}
                        active = contenders(logits, [0, 1], 0)
                        self.assertEqual(rerank(logits, {i: values[i] for i in active}, 0),
                                         rerank(logits, values, 0))

    @unittest.skipIf(torch is None, "requires hosted PyTorch")
    def test_dispersion_normalization_is_scale_invariant_for_large_logits(self):
        small = torch.tensor([10.0, 9.5, 5.0])
        large = small * 10.0
        lp_small = normalized_root_log_probabilities(small, [0, 1, 2])
        lp_large = normalized_root_log_probabilities(large, [0, 1, 2])
        for a, b in zip(lp_small, lp_large, strict=True):
            self.assertAlmostEqual(a, b, places=5)

    @unittest.skipIf(torch is None, "requires hosted PyTorch")
    def test_continuation_value_bounded_and_prefers_productive_advantage(self):
        actions = [{"kind": "attack"}, {"kind": "end_turn"}]
        self.assertEqual(continuation_value(torch.tensor([2.0, 1.0]), actions, []), 0.0)
        strong = continuation_value(torch.tensor([5.0, 0.0]), actions, [0])
        weak = continuation_value(torch.tensor([0.0, 5.0]), actions, [0])
        self.assertTrue(0.0 <= weak < strong <= 1.0)
