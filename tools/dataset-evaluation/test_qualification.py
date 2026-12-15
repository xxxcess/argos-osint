import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import qualification


class QualificationTests(unittest.TestCase):
    def test_missing_panel_has_no_denominators_and_cannot_qualify(self):
        report = qualification.qualify()
        self.assertEqual(report['status'], 'not_qualified')
        for mode in report['modes'].values():
            for lens in mode['lenses'].values():
                self.assertEqual(lens['admission_recall']['total'], 0)
                self.assertIsNone(lens['admission_recall']['rate'])
                self.assertIsNone(lens['end_to_end_yield']['rate'])

    def test_correct_selection_requires_verified_product_and_restart(self):
        frozen, _ = qualification.read(qualification.PROTOCOL)
        protocol = frozen['protocol']
        sha = 'a' * 64

        def score(verified=True, publish=True, producer='neural', restart=True, **changes):
            items = []
            for lens in protocol['lenses']:
                action = dict(lens=lens, fields=['a', 'b'])
                for i in range(30):
                    case = dict(mode='autonomous', label='supported', lens=lens, family=str(i % 2),
                                cluster=str(i), partition='sealed_test', input_sha256=sha,
                                transformations=[], acceptable_neural=[action], acceptable_products=[])
                    receipt = dict(result_id=str(i), result_sha256=sha, input_sha256=sha,
                                   before_session='one', after_session='two')
                    receipt.update(changes)
                    product = dict(action, producer=producer, verified=True, oracle_passed=True,
                                   result_id=str(i), result_sha256=sha, restart=receipt if restart else None)
                    outcome = dict(admitted=[action], publications=[product] if publish else [],
                                   selection=dict(action, producer='neural', verified=verified))
                    items.append(qualification.adjudicate(case, outcome, protocol))
            for family in ('negative-a', 'negative-b'):
                negative = dict(case, family=family, lens=None, label='correct_abstention',
                                acceptable_neural=[])
                items.append(qualification.adjudicate(
                    negative, dict(admitted=[], selection=None, publications=[]), protocol))
            return qualification.report_mode(items, protocol)

        successful = score()
        self.assertTrue(successful['qualified'])
        for lens in successful['lenses'].values():
            self.assertEqual(lens['recovered_neural_yield']['rate'], 1)
            self.assertEqual(lens['recovered_product_yield']['rate'], 1)
        failed = score(verified=False, publish=False)
        self.assertFalse(failed['qualified'])
        self.assertEqual(failed['lenses']['change_investigation']['first_failure'],
                         {'verification': 30})
        self.assertFalse(score(producer='rule')['qualified'])
        self.assertFalse(score(publish=False)['qualified'])
        for mismatch in (dict(restart=False), dict(after_session='one'),
                         dict(result_id='another'), dict(input_sha256='b' * 64),
                         dict(result_sha256='b' * 64)):
            with self.subTest(mismatch=mismatch):
                report = score(**mismatch)
                self.assertFalse(report['qualified'])
                self.assertEqual(report['failed_reopens'], 60)
                for lens in report['lenses'].values():
                    self.assertEqual(lens['verified_neural_yield']['rate'], 1)
                    self.assertEqual(lens['recovered_neural_yield']['rate'], 0)
                    self.assertEqual(lens['recovered_product_yield']['rate'], 0)

    def test_scoped_case_keeps_three_denominators_and_fallback_attribution(self):
        frozen, protocol_hash = qualification.read(qualification.PROTOCOL)
        sha = 'a' * 64
        lens = 'change_investigation'
        action = dict(lens=lens, fields=['date', 'region', 'amount'])
        panel = dict(continuation_budget=2, schema=frozen['schema'], protocol_sha256=protocol_hash, status='sealed',
                     oracle_version='fixture-v1', sources={'s': dict(
                         url='https://example.test', release='v1', retrieved_at='2026-01-01',
                         license='fixture', schema_version='v1', original_sha256=sha,
                     )}, cases=[dict(
                         id='a', mode='assisted', label='supported', lens=lens, family='finance',
                         cluster='period-1', partition='sealed_test', source='s', input_sha256=sha,
                         transformations=['scope: selected time range'],
                         acceptable_neural=[action], acceptable_products=[],
                     )])
        with TemporaryDirectory() as tmp:
            panel_path = Path(tmp) / 'panel.json'
            panel_path.write_text(json.dumps(panel))
            outcomes_path = Path(tmp) / 'outcomes.json'
            _, panel_hash = qualification.read(panel_path)
            outcome = dict(id='a', input_sha256=sha, admitted=[], selection=None,
                           publications=[dict(action, producer='rule', verified=True,
                                              oracle_passed=True)])
            outcomes = dict(continuation_budget=2, panel_sha256=panel_hash, checkpoint_sha256=sha, trainer_sha256=sha,
                            source_commit='a' * 40, cases=[outcome])
            outcomes_path.write_text(json.dumps(outcomes))

            report = qualification.qualify(panel_path, outcomes_path)
            self.assertFalse(report['qualified'])
            assisted = report['modes']['assisted']
            self.assertEqual(assisted['fallback_publications'], 1)
            counts = assisted['lenses'][lens]
            self.assertEqual(counts['admission_recall']['rate'], 0)
            self.assertIsNone(counts['conditional_selection_recall']['rate'])
            self.assertEqual(counts['end_to_end_yield']['rate'], 1)
            self.assertEqual(report['modes']['autonomous']['cases'], 0)

            comparison = qualification.compare(panel_path, dict(v1=outcomes_path,
                                                                  rules=outcomes_path))
            self.assertEqual(comparison['runs']['rules']['modes']['assisted'], assisted)
            outcomes_path.write_text(json.dumps(dict(outcomes, continuation_budget=3)))
            with self.assertRaisesRegex(ValueError, 'different continuation budgets'):
                qualification.compare(panel_path, dict(v1=outcomes_path))

            outcome['selection'] = dict(action, producer='neural', verified=None)
            outcomes_path.write_text(json.dumps(outcomes))
            with self.assertRaisesRegex(ValueError, 'was not admitted'):
                qualification.qualify(panel_path, outcomes_path)

            outcome['input_sha256'] = 'b' * 64
            outcomes_path.write_text(json.dumps(outcomes))
            with self.assertRaisesRegex(ValueError, 'input identity mismatch'):
                qualification.qualify(panel_path, outcomes_path)


if __name__ == '__main__':
    unittest.main()
