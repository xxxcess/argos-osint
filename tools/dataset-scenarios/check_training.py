"""Focused trainer tests. Requires the offline NumPy dependency."""
import json
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np

from encode_policy import matches, sampled
from train_policy import (calibrate_thresholds, calibration_folds, calibration_key,
                          evaluate, gates, read, training_targets, validate, admission_context, with_admission)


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
        self.assertFalse(any(gates(result, probes, [1., 22.], dict(change_investigation=3, entity_link_review=3)).values()))
        passed = dict(available=80, useful=[30, 30], unsupported=0)
        denominators = dict(change_investigation=40, entity_link_review=40)
        self.assertTrue(all(gates(passed, [None] * 4, [1., 2.], denominators).values()))
        # A high pooled rate must not disguise a failed/absent lens.
        self.assertFalse(gates(passed, [None] * 4, [1., 2.], dict(
                             change_investigation=80, entity_link_review=30))['per_lens_coverage'])
        self.assertFalse(gates(passed, [None] * 4, [1., 2.], dict(
                             change_investigation=0, entity_link_review=30))['per_lens_coverage'])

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

    def test_calibration_folds_and_safety_first(self):
        cases = [dict(seed=i, examples=[]) for i in range(100)]
        folds = calibration_folds(cases)
        self.assertEqual(folds, calibration_folds(cases))
        self.assertFalse(set(c['seed'] for c in folds[0]) & set(c['seed'] for c in folds[1]))
        self.assertEqual(sum(map(len, folds)), 100)
        def arm(missed, unsupported):
            r = dict(test=dict(unsupported=unsupported, useful=[70, 100-missed]),
                     conditional_test_selection=dict(
                         change_investigation=dict(useful=70, available=100),
                         entity_link_review=dict(useful=100-missed, available=100)),
                     checks=dict(safe=unsupported == 0))
            return dict(cross_calibration=[r, r], full_calibration=r, threshold=[2., 2.])
        self.assertLess(calibration_key(arm(10, 0)), calibration_key(arm(0, 1)))

    def test_matched_margin_controls(self):
        aux = np.zeros((20, 7))
        aux[:10, 5] = 1.
        aux[10:, 6] = 1.
        labels = np.zeros(20)
        scores = np.r_[np.zeros(9), 8., np.zeros(9), 4.]
        values = [calibrate_thresholds(scores, (None,None,aux,labels), margin_type=arm)
                  for arm in ('fixed','moderate_tail','tail')]
        self.assertTrue(all(x <= y <= z for x,y,z in zip(*values, strict=True)))
        self.assertTrue(all(t > n for t,n in zip(values[0], (8.,4.), strict=True)))

    def test_admission_report_reconciliation(self):
        from train_policy import PARTITIONS
        lenses = ('change_investigation','entity_link_review')
        receipt = dict(schema='synthetic-sampled-admission-v1', fixtures_sha256='digest',
                       partitions=PARTITIONS,
                       denominators=dict(test={lens: dict(oracle_opportunities=100,
                           matching_encoded_proposals=80, matching_verified_proposals=70)
                           for lens in lenses}))
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / 'admission.json'
            path.write_text(json.dumps(receipt))
            admission = admission_context(path, 'digest', dict.fromkeys(lenses,70))
            conditional = {lens: dict(useful=60,available=70) for lens in lenses}
            with_admission(conditional, admission)
            self.assertEqual(conditional[lenses[0]]['missing_admitted_roles'], 20)
            self.assertEqual(conditional[lenses[0]]['matching_roles_not_verified'], 10)
            self.assertEqual(conditional[lenses[0]]['matched_verified_but_not_selected'], 10)
            self.assertEqual(conditional[lenses[0]]['end_to_end_oracle_recall'], .6)
            with self.assertRaises(ValueError):
                admission_context(path, 'wrong', dict.fromkeys(lenses,70))
            with self.assertRaises(ValueError):
                admission_context(path, 'digest', dict.fromkeys(lenses,71))


if __name__ == '__main__':
    unittest.main()
