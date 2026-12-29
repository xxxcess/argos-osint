"""Regression checks for nested synthetic Workstation observations."""
import unittest

import numpy as np

from workstation_env import _sample_summaries, _summaries


class WorkstationSampleTests(unittest.TestCase):
    def test_each_lens_matches_independently_gathered_rows(self):
        rng = np.random.default_rng(301)
        shape = (5, 192)
        order = rng.random(shape).argsort(axis=1)
        fields = (rng.random(shape), rng.normal(size=shape),
                  rng.integers(28, size=shape), rng.normal(size=shape),
                  rng.integers(4, size=shape), rng.normal(size=shape),
                  rng.random(shape) < .1, rng.normal(size=shape))
        for sizes in ((32, 96), (22, 72)):
            samples = _sample_summaries(fields, order, *sizes)
            for size, actual in zip(sizes, samples, strict=True):
                selected = tuple(np.take_along_axis(x, order[:, :size], axis=1)
                                 for x in fields)
                np.testing.assert_array_equal(actual, _summaries(selected))

    def test_detail_only_and_unseen_rows_do_not_leak_into_coarse_view(self):
        shape = (1, 192)
        order = np.arange(192)[None, ::-1]
        missing = np.zeros(shape, dtype=bool)
        missing[0, order[0, 32:40]] = True
        missing[0, order[0, 96:]] = True
        values = np.zeros(shape)
        keys = np.zeros(shape, dtype=int)
        fields = values, values, keys, values, keys, values, missing, values
        coarse, detail = _sample_summaries(fields, order, 32, 96)
        self.assertEqual(coarse[0, 3, 0], 0.)
        self.assertAlmostEqual(detail[0, 3, 0], (8 / 96) / .25)
