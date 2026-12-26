"""Focused trainer tests. Requires the offline NumPy dependency."""
import json
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np

from encode_policy import matches, sampled
from train_policy import (_forward_with_fp_hinge, calibrate_thresholds, calibration_folds,
                          calibration_key, evaluate, fit_seeded, gates, read, training_targets,
                          validate, admission_context, with_admission)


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
        def arm(missed, unsupported, margin='fixed'):
            r = dict(test=dict(unsupported=unsupported, useful=[70, 100-missed]),
                     conditional_test_selection=dict(
                         change_investigation=dict(useful=70, available=100),
                         entity_link_review=dict(useful=100-missed, available=100)),
                     checks=dict(safe=unsupported == 0))
            return dict(cross_calibration=[r, r], full_calibration=r, threshold=[2., 2.], margin=margin)
        self.assertLess(calibration_key(arm(10, 0)), calibration_key(arm(0, 1)))
        self.assertLess(calibration_key(arm(2, 0, 'moderate_tail')), calibration_key(arm(0, 0, 'fixed')))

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

    def test_fp_hinge_gradient_matches_finite_differences(self):
        rng = np.random.default_rng(123)
        n, c_len, p_len, aux_dim = 6, 3, 2, 15
        cols = (rng.normal(size=(n, c_len, 12)), np.full((n, c_len, 1), 1.0 / c_len))
        pairs = (rng.normal(size=(n, p_len, 4)), np.full((n, p_len, 1), 1.0 / p_len))
        aux = rng.normal(size=(n, aux_dim))
        labels = np.array([0.0, 0.0, 0.0, 1.0, 1.0, 1.0])
        sample = (cols, pairs, aux, labels)
        params = {}
        for name, size, out in (('columns', 12, 16), ('pairs', 4, 16),
                                ('hidden', 32 + aux_dim, 16), ('scorer', 16, 1)):
            params[name] = rng.normal(0, 0.3, (size, out))
            params[name + '_bias'] = rng.normal(0, 0.3, out)
        # Ensure at least one negative example has score > -0.5 so hinge activates.
        params['scorer_bias'] = np.array([1.2])
        fp_hinge = 0.15

        def loss_fn(p):
            s, _ = _forward_with_fp_hinge(p, sample, fp_hinge=fp_hinge)
            bce = np.logaddexp(0.0, s) - labels * s
            hinge = np.where(labels == 0.0, fp_hinge * np.maximum(0.0, s + 0.5) ** 2, 0.0)
            return float(np.mean(bce + hinge))

        scores, grads = _forward_with_fp_hinge(params, sample, fp_hinge=fp_hinge)
        self.assertTrue(np.any((labels == 0.0) & (scores > -0.5)))
        eps = 1e-6
        for key in ('scorer', 'scorer_bias', 'hidden', 'columns', 'pairs'):
            idx = (0, 0) if params[key].ndim == 2 else (0,)
            orig = params[key][idx]
            params[key][idx] = orig + eps
            hi = loss_fn(params)
            params[key][idx] = orig - eps
            lo = loss_fn(params)
            params[key][idx] = orig
            num_grad = (hi - lo) / (2 * eps)
            self.assertAlmostEqual(grads[key][idx], num_grad, places=5)

    def test_swa_and_fp_hinge_fit_determinism(self):
        rng = np.random.default_rng(7)
        cases = []
        for lens in ('change_investigation', 'entity_link_review'):
            for useful in (False, True):
                for _ in range(4):
                    cases.append(dict(examples=[dict(
                        useful=useful,
                        input=dict(
                            fields=dict(
                                lens=lens,
                                eligible=True,
                                columns=rng.normal(size=(2, 12)).tolist(),
                                pairs=rng.normal(size=(2, 4)).tolist(),
                            ),
                            context=rng.normal(size=5).tolist(),
                            evidence=rng.normal(size=8).tolist(),
                        ),
                    )]))
        p1 = fit_seeded(cases, seed=42, batch_size=8, fp_hinge=0.15, swa_last=40)
        p2 = fit_seeded(cases, seed=42, batch_size=8, fp_hinge=0.15, swa_last=40)
        for key in p1:
            np.testing.assert_allclose(p1[key], p2[key], rtol=0, atol=0)

    def test_sealed_link_floor_freezes_choice_before_grading(self):
        from sealed_panel_report import _decisions
        link = dict(candidate_id='link:f0-f1', lens='entity_link_review', primary=True,
                    fields=[0, 1], admitted=True, score=2.0, verified=True)
        change = dict(candidate_id='change:o2:g3:t4', lens='change_investigation',
                      primary=False, admitted=True, score=3.0, verified=True)
        res = dict(candidates=[link, change], primary=link, expanded=change,
                   embedded={'k1': dict(link, producer='neural_policy'),
                             'k3': dict(change, producer='neural_policy')})
        columns = ['id', 'code', 'day', 'group', 'cost']
        targets = dict(entity_link_review=['code', 'id'],
                       change_investigation=['day', 'group', 'cost'])
        for verified in (True, False):
            link['verified'] = verified
            row = _decisions(res, columns, targets)
            self.assertEqual(row['k3_link_floor'], row['k1'])
            self.assertEqual(row['k3_link_floor']['unsupported'], not verified)
            self.assertEqual(row['k3']['decision'], 'change_investigation')
            self.assertEqual(row['before_arbitration']['k3']['entity_link_review']
                             ['verified_on_task'], verified)
        link['score'] = None
        res['primary'] = None
        res['embedded']['k1'] = dict(producer='deterministic_rule', lens='pulse',
                                     candidate_id='Pulse:2')
        row = _decisions(res, columns, targets)
        self.assertEqual(row['k3_link_floor'], row['k3'])
        self.assertEqual(row['k1']['decision'], 'abstain')
        self.assertEqual(row['embedded']['k1']['outcome'], 'ungraded_other_lens')

    def test_sealed_panel_helpers_and_ineligible_controls(self):
        from sealed_panel_report import (
            UNSEEN_DOMAINS, ineligible_table, parse_candidate_roles, sealed_scenario,
        )
        from scenarios import DOMAINS
        self.assertFalse({d[0] for d in UNSEEN_DOMAINS} & {d[0] for d in DOMAINS})
        s0 = sealed_scenario(0)
        self.assertEqual(s0, sealed_scenario(0))
        self.assertEqual(s0.epoch.weekday(), 0)
        self.assertEqual(s0.split, 'sealed_unseen')
        cols = ['a', 'b', 'c', 'd']
        self.assertEqual(
            parse_candidate_roles(dict(lens='change_investigation', candidate_id='change:o2:g0:t3'), cols),
            ['c', 'a', 'd'],
        )
        self.assertEqual(
            parse_candidate_roles(dict(lens='entity_link_review', candidate_id='link:f3-f1', fields=[3, 1]), cols),
            ['b', 'd'],
        )
        for i in range(4):
            tbl = ineligible_table(i, 1000)
            self.assertEqual(tbl['id'], 1000 + i)
            self.assertEqual(len(tbl['rows']), 300)


if __name__ == '__main__':
    unittest.main()
