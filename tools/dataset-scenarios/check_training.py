"""Focused trainer tests. Requires the offline NumPy dependency."""
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np

from encode_policy import matches, sampled
from train_policy import calibrate_thresholds, evaluate, gates, read, training_targets, validate


class TrainingTests(unittest.TestCase):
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

    def test_tail_aware_threshold_calibration(self):
        # Lens 0: 40 tight negatives with one high outlier (heavy tail).
        # Lens 1: only 4 negatives (small calibration sample).
        aux = np.zeros((44, 7))
        aux[:40, 5] = 1.0
        aux[40:, 6] = 1.0
        labels = np.zeros(44)
        logits = np.concatenate([np.zeros(39), np.array([3.0]), np.full(4, 1.5)])
        thr = calibrate_thresholds(logits, (None, None, aux, labels))
        # Both lenses must exceed neg_max + 0.5 due to tail spread / small sample size.
        self.assertGreater(thr[0], 3.5)
        self.assertGreater(thr[1], 2.0)


if __name__ == '__main__':
    unittest.main()
