import unittest
import tempfile
from pathlib import Path
import numpy as np
from resource_policy import Memory, Allocator
from controlled_rank_protocol import cases
from resource_drift import detect, sustained


class ResourceTests(unittest.TestCase):
    def test_bounded_recovery(self):
        m = Memory()
        for i in range(10000):
            m.add(i, float(i), True)
        size = len(m.snapshot())
        self.assertEqual(size, 184)
        restored = Memory.restore(m.snapshot())
        self.assertEqual(m.snapshot(), restored.snapshot())
        self.assertAlmostEqual(restored.mean, 4999.5)
        self.assertAlmostEqual(restored.std, np.std(np.arange(10000)))
        self.assertEqual(set(restored.ids), set(range(9984, 10000)))
        self.assertEqual(restored.hits, 10000)
        restored.add(10000, np.nan, True)
        self.assertEqual(
            (restored.missing, restored.n, restored.hits), (1, 10000, 10001)
        )
        self.assertEqual(restored.mean, 4999.5)
        self.assertEqual(len(restored.snapshot()), size)

    def test_empty_and_drift(self):
        self.assertEqual(detect([]), (0, 0))
        self.assertTrue(np.isnan(Memory().std))
        self.assertEqual(detect(enumerate([1.5, 1.5, 0.5])), (0, 1))
        self.assertEqual(sustained([1.2, 1.2, 1.3, 1.2]), 1)
        self.assertEqual(sustained([0.0, 0.0, 0.0, 10.0]), 0)
        self.assertEqual(sustained([-2.0, -2.0, -2.0, -2.0]), -1)

    def test_quadratic_weight_order(self):
        x = np.arange(24, dtype=float).reshape(3, 8) / 24
        expected = [[*row, *(row[i] * row[j] for i in range(8) for j in range(i, 8))]
                    for row in x]
        np.testing.assert_array_equal(Allocator.expand(x, True), expected)

    def test_split_and_io(self):
        with self.assertRaises(ValueError):
            Allocator.fit(cases("heldout", 400, 1))
        train = cases("train", 100, 2)
        for mode in (False, True):
            m = Allocator.fit(train, mode)
            with tempfile.TemporaryDirectory() as d:
                path = Path(d) / "model.json"
                m.save(path)
                x = np.linspace(0, 1, 24).reshape(3, 8)
                np.testing.assert_allclose(m.score(x), Allocator.load(path).score(x))
                np.testing.assert_allclose(m.score(x)[:1], m.score(x[:1]))
                for bad in [
                    np.zeros((1, 7)),
                    np.full((1, 8), np.nan),
                    np.full((1, 8), 1.5),
                ]:
                    with self.assertRaises(ValueError):
                        m.score(bad)

    def test_no_target_peeking(self):
        from resource_tables import sample

        for mode in ["cheap", "shared"]:
            a = np.arange(1000, dtype=float)
            model = Allocator.fit(cases("train", 100, 2))
            first = next(sample(a, 10, None, mode, 123, model))
            # The first complement draw is randomized again from sorted unvisited IDs.
            rng = np.random.default_rng(123)
            rng.permutation(len(a))
            selected = rng.choice(len(a), 10, replace=False)
            a[np.setdiff1d(np.arange(len(a)), selected)] = np.nan
            self.assertEqual(first, next(sample(a, 10, None, mode, 123, model)))


class ProtectedSampleTests(unittest.TestCase):
    def test_screen_only_preserves_order_and_ties(self):
        from resource_tables import cues

        observed = np.array([-1, 1, 0, -1, -1, 0, 1, -1], dtype=np.int8)
        ids = np.array([7, 0, 4, 3])
        for side in (None, (np.ones(8), np.zeros(8))):
            full, features = cues(ids, observed, 4, side)
            scores, skipped = cues(ids, observed, 4, side, features=False)
            np.testing.assert_array_equal(scores, full)
            self.assertEqual(features.shape, (4, 8))
            self.assertIsNone(skipped)

    def test_budget_and_sentinel_retention(self):
        from resource_tables import sample

        x = np.arange(1000, dtype=float)
        x[100:120] = np.nan
        model = Allocator.fit(cases("train", 100, 2))
        for mode in ["cheap", "shared", "protected", "stratified", "uniform"]:
            rows = list(sample(x, 10, None, mode, 42, model))
            self.assertEqual(
                [r["probes"] for r in rows], [10, 50, 100, 250, 500, 750, 1000]
            )
            self.assertEqual(rows[-1]["hits"], 20)
            self.assertAlmostEqual(rows[-1]["mean"], np.nanmean(x))
