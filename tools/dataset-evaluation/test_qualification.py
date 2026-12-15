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

    def test_scoped_case_keeps_three_denominators_and_fallback_attribution(self):
        frozen, protocol_hash = qualification.read(qualification.PROTOCOL)
        sha = 'a' * 64
        lens = 'change_investigation'
        action = dict(lens=lens, fields=['date', 'region', 'amount'])
        panel = dict(schema=frozen['schema'], protocol_sha256=protocol_hash, status='sealed',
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
            outcomes = dict(panel_sha256=panel_hash, checkpoint_sha256=sha, trainer_sha256=sha,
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
