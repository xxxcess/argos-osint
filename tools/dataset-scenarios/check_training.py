"""Focused trainer tests. Requires the offline NumPy dependency."""
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from encode_policy import matches, sampled
from train_policy import evaluate, gates, read, training_targets, validate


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

    def test_reusing_inputs_preserves_seeded_fits(self):
        import numpy as np
        from train_policy import LENSES, _fit_batch, batch, fit_seeded

        cases = [dict(examples=[
            dict(input=dict(fields=dict(lens=lens, columns=[[0.5] * 12], pairs=[[0.2] * 4]),
                            context=[0.0] * 5, evidence=[0.0] * 8), useful=label)
            for lens in LENSES for label in (True, False)
        ])]
        inputs = batch(cases)
        for array in (*inputs[0], *inputs[1], *inputs[2:]):
            array.flags.writeable = False
        for seed in (42, 137):
            expected = fit_seeded(cases, seed=seed, batch_size=4)
            actual = _fit_batch(inputs, seed=seed, batch_size=4)
            for key in expected:
                np.testing.assert_array_equal(actual[key], expected[key])


if __name__ == '__main__':
    unittest.main()
