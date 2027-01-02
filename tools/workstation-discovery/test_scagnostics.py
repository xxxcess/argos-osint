"""Run with python -m unittest test_scagnostics from this directory."""

import json
import unittest

import numpy as np
from scipy.sparse.csgraph import minimum_spanning_tree
from scipy.spatial.distance import cdist

from scagnostics import _mst, select_pairs


class ScatterplotTests(unittest.TestCase):
    def test_geometry_matches_full_distance_graph(self):
        rng = np.random.default_rng(15)
        for n in (5, 50, 144, 50):
            points = rng.random((n, 2))
            a, b, w = _mst(points)
            reference = minimum_spanning_tree(cdist(points, points))
            self.assertEqual(len(w), n - 1)
            self.assertAlmostEqual(w.sum(), reference.sum())
            np.testing.assert_allclose(w, np.linalg.norm(points[a] - points[b], axis=1))

    def test_selects_u_shape_even_with_zero_monotonicity(self):
        t = np.linspace(-1, 1, 160)
        table = np.random.default_rng(16).normal(size=(len(t), 30))
        table[:, 12] = t
        table[:, 13] = t**2
        i, j, score, d = select_pairs(table, max_pairs=8)[0]
        self.assertEqual((i, j), (12, 13))
        self.assertLess(d["monotonic"], 0.001)
        self.assertGreater(d["striated"], 0.75)
        self.assertGreater(score, 0.8)

    def test_ties_duplicates_and_constants(self):
        y = np.repeat(np.arange(9), 7)
        x = np.column_stack((y, y * 0, -3 * y))
        result = select_pairs(x)
        self.assertEqual(len(result), 1)
        i, j, score, d = result[0]
        self.assertEqual((i, j), (0, 2))
        self.assertAlmostEqual(score, 1.0)
        self.assertAlmostEqual(d["monotonic"], 1.0)
        self.assertAlmostEqual(d["stringy"], 1.0)
        self.assertEqual(select_pairs(x[:, :2]), [])

    def test_cluster_and_outlier(self):
        rng = np.random.default_rng(187)
        islands = rng.normal(0, 0.05, size=(256, 2))
        islands[:128] += 1
        spike = np.vstack((rng.normal(size=(256, 2)), [25, 30]))
        self.assertGreater(select_pairs(islands)[0][3]["clumpy"], 0.75)
        self.assertGreater(select_pairs(spike)[0][3]["outlying"], 0.60)

    def test_repeatable_budget_and_output(self):
        x = np.random.default_rng(18).normal(size=(48, 132))
        original = x.copy()
        pairs = select_pairs(x, seed=22, max_pairs=10)
        self.assertEqual(len(pairs), 10)
        self.assertEqual(len({(i, j) for i, j, _, _ in pairs}), 10)
        self.assertEqual(pairs, select_pairs(x, seed=22, max_pairs=10))
        self.assertEqual(pairs, sorted(pairs, key=lambda p: -p[2]))
        json.dumps(pairs, allow_nan=False)
        for i, j, value, profile in pairs:
            self.assertTrue(0 <= i < j < x.shape[1])
            self.assertTrue(0 <= value <= 1)
            self.assertTrue(all(0 <= v <= 1 for v in profile.values()))
        np.testing.assert_array_equal(x, original)

    def test_degenerate_and_invalid_inputs(self):
        self.assertEqual(select_pairs(np.empty((0, 3))), [])
        self.assertEqual(select_pairs(np.zeros((32, 0))), [])
        self.assertEqual(select_pairs(np.eye(5), max_pairs=0), [])
        for bad in (np.ones(20), [[np.nan]], [[np.inf]]):
            with self.assertRaises(ValueError):
                select_pairs(bad)
        with self.assertRaises(ValueError):
            select_pairs(np.eye(5), max_pairs=-1)


if __name__ == "__main__":
    unittest.main()
