"""Focused trainer tests. Requires the offline NumPy dependency."""
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np

from encode_policy import matches, sampled
from train_policy import batch, forward, evaluate, gates, read, training_targets, validate


class TrainingTests(unittest.TestCase):
    def test_sampled_gradients_ignore_padding_in_unequal_sets(self):
        rng = np.random.default_rng(42)
        examples = []
        for count in (1, 3):
            fields = dict(lens="entity_link_review", columns=rng.random((count, 12)),
                          pairs=rng.random((4 - count, 4)))
            examples.append(dict(useful=count == 1, input=dict(fields=fields, context=[0.] * 5)))
        data = batch([dict(examples=examples)])
        params = {}
        for key, size, width in (("columns", 12, 16), ("pairs", 4, 16),
                                 ("hidden", 39, 16), ("scorer", 16, 1)):
            params[key] = rng.uniform(.01, .05, (size, width))
            params[key + "_bias"] = np.full(width, .05)
        scores, grads = forward(params, data, train=True)
        for i, example in enumerate(examples):
            single = batch([dict(examples=[example])])
            np.testing.assert_allclose(forward(params, single), scores[i:i+1], rtol=1e-12)
        for key, weights in params.items():
            values = []
            for shift in (1e-5, -1e-5):
                changed = weights.copy()
                changed.flat[0] += shift
                logits = forward({**params, key: changed}, data)
                values.append(np.mean(np.logaddexp(0, logits) - data[-1] * logits))
            self.assertAlmostEqual(grads[key].flat[0], (values[0] - values[1]) / 2e-5, places=7)

    def test_guarded_splits(self):
        case = sampled(0)
        row = dict(seed=0, split=case.split, rows=case.size, examples=[])
        self.assertEqual(validate(row, 0), 'train')
        for modified in [dict(split='test'), dict(seed=1), dict(rows=256), dict(answer=3)]:
            with self.assertRaises(ValueError):
                validate({**row, **modified}, 0)
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / 'partial'
            path.write_bytes(b'')
            with self.assertRaises(ValueError):
                read(path)

    def test_needs_both_verification_and_planted_support(self):
        roles = dict(entity='x', code='y', time='t', group='g', value='v')
        ex = dict(verified=True, input=dict(fields=dict(lens='entity_link_review')),
                  roles=['y', 'x'])
        facts = dict(repeated_pairs=2)
        self.assertTrue(matches(ex, roles, facts))
        self.assertFalse(matches(dict(ex, verified=False), roles, facts))
        self.assertFalse(matches(dict(ex, roles=['x', 'g']), roles, facts))
        self.assertFalse(matches(ex, roles, {}))
        ex.update(input=dict(fields=dict(lens='change_investigation')), roles=['t', 'g', 'v'])
        facts = dict(week_distance=1, periods=[dict(n=20), dict(n=10)])
        self.assertTrue(matches(ex, roles, facts))
        self.assertFalse(matches(ex, roles, dict(facts, week_distance=2)))
        self.assertFalse(matches(ex, roles, dict(facts, periods=[dict(n=20), dict(n=1)])))

    def test_training_ambiguity_preserves_grading_labels(self):
        example = dict(input=dict(fields=dict(lens='change_investigation'),
                                  evidence=[0] * 7 + [1]), useful=True)
        targets, count = training_targets([dict(examples=[example])])
        self.assertTrue(example['useful'])
        self.assertEqual(count, 1)
        self.assertFalse(targets[0]['examples'][0]['useful'])

    def test_one_decision_and_conservative_promotion(self):
        examples = [dict(input=dict(fields=dict(lens=lens)), useful=ok)
                    for lens, ok in [('change_investigation', False), ('entity_link_review', True)]]
        cases = [dict(examples=examples)] * 3 + [dict(examples=[])]
        result, probes = evaluate(cases, [0, 1, 2, 2, 2, 3], [1., 1.])
        self.assertEqual(result, dict(available=3, useful=[0, 1], unsupported=1, abstained=2))
        self.assertFalse(any(gates(result, probes, [1., 22.]).values()))
        passed = dict(available=80, useful=[30, 30], unsupported=0)
        self.assertTrue(all(gates(passed, [None] * 4, [1., 2.]).values()))


if __name__ == '__main__':
    unittest.main()
