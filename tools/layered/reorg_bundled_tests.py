"""One-shot evidence switching with a fixed default, price and miss charge."""
import unittest

import numpy as np

from reorg_bundled import (PRICE, choose, filtered, fit, paired, studio_choice, studio_rows,
                            vigil_available, vigil_design)


class PackagedTests(unittest.TestCase):
    def test_misses_change_only_the_selective_fit(self):
        x = np.ones((4, 1))
        correct = np.array([[0, 1, 0], [0, 1, 0], [1, 0, 1], [1, 1, 1]], bool)
        misses = np.zeros_like(correct)
        misses[2, 1] = True
        gates = fit(x, correct, misses)
        np.testing.assert_array_equal(choose(x, gates["learned"]), [1]*4)
        np.testing.assert_array_equal(choose(x, gates["selective"], np.ones_like(correct)), [0]*4)
        # A miss shared with the default incurs no new penalty.
        misses[2, 0] = True
        same = fit(x, correct, misses)
        np.testing.assert_array_equal(same["learned"], same["selective"])

    def test_price_tie_and_mask_leave_the_original_eligible(self):
        x = np.eye(3)
        gains = np.array([[0., PRICE, 0.], [0., 2*PRICE, 1.], [0., 2*PRICE, 1.]])
        allowed = np.array([[1, 1, 1], [1, 1, 0], [1, 0, 0]], bool)
        actual = choose(x, gains, allowed)
        np.testing.assert_array_equal(actual, [0, 1, 0])
        for i in reversed(range(len(x))):
            self.assertEqual(actual[i], choose(x[i:i+1], gains, allowed[i:i+1])[0])

    def test_filter_keeps_focus_and_never_moves_observations(self):
        x = np.zeros((3, 5, 8, 9))
        x[:, 0, 2, 0] = 1
        x[:, 2, 3, [0, 7]] = 1
        x[:, 4, 0, [0, 8]] = 1
        ids = [7, 8]
        out = filtered(x, ids, np.arange(3))
        np.testing.assert_array_equal(out[0], x[0])
        np.testing.assert_array_equal(out[:, 4], x[:, 4])
        np.testing.assert_array_equal(out[1, 2], x[1, 2])
        self.assertFalse(out[1, 0].any())
        self.assertFalse(out[2, :4].any())
        legal = np.array([[1, 1], [1, 1], [0, 1]], bool)
        np.testing.assert_array_equal(vigil_available(vigil_design(out, ids), legal),
                                      [[True, True, True], [True, False, True], [True, False, False]])

    def test_studio_preserves_admission_and_is_blind_to_grades(self):
        candidates = [dict(score=0.8, fields=[0], candidate_id="first", primary=True),
                      dict(score=1., fields=[0], candidate_id="second", primary=False)]
        row = dict(candidates=candidates, grades=[["first", "wrong_roles"], ["second", "hit"]],
                   base=dict(primary="first", expanded="second"))
        gate = np.zeros((5, 3))
        gates = {"selective": gate}
        primary = list(studio_rows([row], "primary"))[0][0]
        self.assertEqual(studio_choice([], "selective", gates), (None, 0))
        self.assertEqual(studio_choice(primary, "selective", gates), ("first", 0))
        gate[0, 1] = PRICE
        self.assertEqual(studio_choice(candidates, "selective", gates), ("second", 0))
        gate[0, 1] += 0.001
        for grade in ("wrong_roles", "ungraded", "hit"):
            row["grades"][0][1] = grade
            expanded = list(studio_rows([row], "expanded"))[0][0]
            self.assertEqual(studio_choice(expanded, "selective", gates), ("first", 1))
        row["base"]["primary"] = "second"
        with self.assertRaises(ValueError):
            list(studio_rows([row], "primary"))

    def test_no_contrasts_default_and_no_significance_claim(self):
        x = np.empty((0, 5))
        gates = fit(x, np.empty((0, 3)))
        self.assertFalse(gates["selective"].any())
        hits = np.array([True, False])
        self.assertEqual(paired(hits, hits), dict(added=0, lost=0, net=0, sign_p=1.))


if __name__ == "__main__":
    unittest.main()
