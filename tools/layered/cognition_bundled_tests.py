"""Selection and safety invariants for paired runner-up review."""
import unittest

import numpy as np

from cognition_bundled import control, evaluate, fit, rival, show, tail


class ReviewTests(unittest.TestCase):
    def test_empty_forced_action_and_invalid_inputs(self):
        self.assertIsNone(rival(None, {}))
        self.assertIsNone(rival("wait", {"wait": 1.}))
        with self.assertRaises(ValueError):
            rival("blocked", {"wait": 1.})
        with self.assertRaises(ValueError):
            rival("wait", {"wait": np.nan})

    def test_wait_fallback_offers_highest_legal_score_without_promoting_it(self):
        scores = {"wait": .2, "a": .42, "b": .38}
        item = rival("wait", scores)
        self.assertEqual(item.option, "a")
        self.assertAlmostEqual(item.features[3], .04)
        self.assertEqual(item.features[4], 1.)
        self.assertEqual(rival("a", scores).option, "b")

    def test_ties_and_no_training_contrasts(self):
        item = rival("first", {"first": 5., "second": 5., "third": 5.})
        gate = fit([item, None], [False, False])
        self.assertEqual(gate["n"], 1)
        self.assertEqual(item.option, "second")
        self.assertTrue(show(item, "gap", gate))
        self.assertFalse(show(item, "learned", gate))
        self.assertFalse(show(None, "all", gate))

    def test_uniform_budget_and_exact_tail(self):
        mask = np.array([True, False, True, False, True])
        chosen = control(mask, 2)
        self.assertEqual(chosen.sum(), 2)
        self.assertFalse((chosen & ~mask).any())
        np.testing.assert_array_equal(chosen, control(mask, 2))
        self.assertAlmostEqual(tail(4, 2, 2, 2), 1/6)
        self.assertEqual(tail(0, 0, 0, 0), 1.)

    def test_review_keeps_misses_and_does_not_double_count_acceptable_options(self):
        item = rival("wait", {"wait": .51, "inspect": .49})
        train = ([item], [True], [False], [False])
        test = ([item]*3, [False, True, True], [True, True, False], [True, False, False])

        def review(i, mode, gate):
            return item.option if mode != "base" and show(item, mode, gate) else None

        stats = evaluate(train, test, review, review)
        self.assertEqual(stats["top_hits"], 2)
        self.assertEqual(stats["all"]["covered"], 3)
        self.assertEqual(stats["all"]["missed_with_option"], 1)
        self.assertEqual(stats["all"]["at_risk"], 1)
        # A helpful held-out option cannot enable a gate trained on zero gains.
        self.assertEqual(stats["learned"]["shown"], 0)


if __name__ == "__main__":
    unittest.main()
