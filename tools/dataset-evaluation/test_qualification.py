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

    def score_mode(self, verified=True, publish=True, producer='neural', restart=True,
                   extra_case=None, **changes):
        frozen, _ = qualification.read(qualification.PROTOCOL)
        protocol = frozen['protocol']
        sha = 'a' * 64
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
        if extra_case:
            items.append(qualification.adjudicate(*extra_case, protocol))
        return qualification.report_mode(items, protocol)

    def test_correct_selection_requires_verified_product_and_restart(self):
        successful = self.score_mode()
        self.assertTrue(successful['qualified'])
        for lens in successful['lenses'].values():
            self.assertEqual(lens['recovered_neural_yield']['rate'], 1)
            self.assertEqual(lens['recovered_product_yield']['rate'], 1)
        failed = self.score_mode(verified=False, publish=False)
        self.assertFalse(failed['qualified'])
        self.assertEqual(failed['lenses']['change_investigation']['first_failure'],
                         {'verification': 30})
        self.assertFalse(self.score_mode(producer='rule')['qualified'])
        self.assertFalse(self.score_mode(publish=False)['qualified'])
        for mismatch in (dict(restart=False), dict(after_session='one'),
                         dict(result_id='another'), dict(input_sha256='b' * 64),
                         dict(result_sha256='b' * 64)):
            with self.subTest(mismatch=mismatch):
                report = self.score_mode(**mismatch)
                self.assertFalse(report['qualified'])
                self.assertEqual(report['failed_reopens'], 60)
                for lens in report['lenses'].values():
                    self.assertEqual(lens['verified_neural_yield']['rate'], 1)
                    self.assertEqual(lens['recovered_neural_yield']['rate'], 0)
                    self.assertEqual(lens['recovered_product_yield']['rate'], 0)

    def test_publication_gates_cover_ambiguous_cases_and_unverified_winners(self):
        sha = 'a' * 64
        fallback = dict(lens='entity_link_review', fields=['a', 'b'])
        ambiguous = dict(mode='autonomous', label='ambiguous', lens=None, family='ambiguity',
                         cluster='ambiguous-1', partition='sealed_test', input_sha256=sha,
                         transformations=[], acceptable_neural=[], acceptable_products=[])
        publication = dict(fallback, producer='rule', verified=True, oracle_passed=True,
                           result_id='ambiguous-1', result_sha256=sha)
        outcome = dict(admitted=[], selection=None, publications=[publication])
        report = self.score_mode(extra_case=(ambiguous, outcome))
        self.assertFalse(report['qualified'])
        self.assertEqual(report['unsupported_publications'], 1)

        ambiguous['acceptable_products'] = [fallback]
        report = self.score_mode(extra_case=(ambiguous, outcome))
        self.assertFalse(report['qualified'])
        self.assertEqual(report['failed_reopens'], 1)
        publication['restart'] = dict(result_id='ambiguous-1', result_sha256=sha, input_sha256=sha,
                                      before_session='one', after_session='two')
        self.assertTrue(self.score_mode(extra_case=(ambiguous, outcome))['qualified'])

        publication['producer'] = 'neural'
        report = self.score_mode(extra_case=(ambiguous, outcome))
        self.assertFalse(report['qualified'])
        self.assertEqual(report['unsupported_publications'], 1)

        supported = dict(ambiguous, label='supported', lens='entity_link_review', family='0',
                         acceptable_neural=[fallback], acceptable_products=[])
        outcome['admitted'] = [fallback]
        for verification in (False, None):
            outcome['selection'] = dict(fallback, producer='neural', verified=verification)
            with self.subTest(verification=verification):
                report = self.score_mode(extra_case=(supported, outcome))
                self.assertFalse(report['qualified'])
                self.assertEqual(report['unsupported_publications'], 1)

    def test_wrong_rule_selection_is_not_a_correct_abstention(self):
        negative = dict(mode='autonomous', label='correct_abstention', lens=None,
                        family='negative-c', cluster='negative-c', partition='sealed_test',
                        input_sha256='a' * 64, transformations=[], acceptable_neural=[],
                        acceptable_products=[])
        fallback = dict(lens='entity_link_review', fields=['a', 'b'])
        wrong_rule = dict(admitted=[], selection=dict(fallback, producer='rule', verified=False),
                          publications=[])
        report = self.score_mode(extra_case=(negative, wrong_rule))
        self.assertEqual(report['unsupported_selections'], 1)
        self.assertEqual(report['correct_abstention']['hits'], 2)
        self.assertEqual(report['correct_abstention']['total'], 3)

    def test_duplicate_publications_fail_but_distinct_continuation_can_qualify(self):
        sha = 'a' * 64
        action = dict(lens='entity_link_review', fields=['a', 'b'])
        supported = dict(mode='autonomous', label='supported', lens=action['lens'],
                         family='0', cluster='duplicate-test', partition='sealed_test',
                         input_sha256=sha, transformations=[], acceptable_neural=[action],
                         acceptable_products=[])
        restart = dict(result_id='initial-result', result_sha256=sha, input_sha256=sha,
                       before_session='one', after_session='two')
        publication = dict(action, producer='neural', verified=True, oracle_passed=True,
                           result_id='initial-result', result_sha256=sha, restart=restart)
        outcome = dict(admitted=[action], selection=dict(action, producer='neural', verified=True))
        for result_id, digest in (
            (publication['result_id'], publication['result_sha256']),
            (publication['result_id'], 'b' * 64),
            ('reissued-result', publication['result_sha256']),
        ):
            with self.subTest(result_id=result_id, digest=digest):
                additional = dict(publication, result_id=result_id, result_sha256=digest,
                                  restart=dict(publication['restart'], result_id=result_id,
                                               result_sha256=digest))
                duplicate_outcome = dict(outcome, publications=[publication, additional])
                report = self.score_mode(extra_case=(supported, duplicate_outcome))
                self.assertFalse(report['qualified'])
                self.assertEqual(report['duplicate_publications'], 1)

        distinct_action = dict(action, fields=['a', 'c'])
        supported['acceptable_products'] = [distinct_action]
        distinct = dict(publication, **distinct_action, producer='rule',
                        result_id='rule-continuation', result_sha256='b' * 64,
                        restart=dict(publication['restart'], result_id='rule-continuation',
                                     result_sha256='b' * 64))
        report = self.score_mode(extra_case=(supported, dict(outcome, publications=[publication, distinct])))
        self.assertTrue(report['qualified'])
        self.assertEqual(report['duplicate_publications'], 0)
        self.assertEqual(report['repeated_publications'], 1)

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
