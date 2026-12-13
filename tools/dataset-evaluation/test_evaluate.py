"""Offline regression tests for the real-data holdout."""

import json
from pathlib import Path
import shutil
import tempfile
import unittest

import evaluate


class HoldoutTests(unittest.TestCase):
    def test_frozen_collection_and_attribution(self):
        self.assertEqual(evaluate.verify(), {'snapshots': 8, 'rows': 4668, 'reference_checks': 17})
        datasets = evaluate.read(evaluate.ROOT / 'manifest.json')['datasets']
        for entry in datasets.values():
            with self.subTest(name=entry['file']):
                self.assertTrue(entry['credit'] and entry['source'] and entry['license'] and entry['selection'])
                self.assertRegex(entry['snapshot'], r'/blob/[0-9a-f]{40}/')
                self.assertRegex(entry['source_sha256'], r'^[0-9a-f]{64}$')
        self.assertEqual({f.name for f in (evaluate.ROOT / 'snapshots').glob('*.csv')},
                         {Path(entry['file']).name for entry in datasets.values()})

    def test_drift_and_wrong_usage_are_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in ['tasks.json', 'manifest.json']:
                shutil.copy(evaluate.ROOT / name, root)
            shutil.copytree(evaluate.ROOT / 'snapshots', root / 'snapshots')
            with (root / 'snapshots/events.csv').open('ab') as f:
                f.write(b'\n')
            with self.assertRaisesRegex(ValueError, 'snapshot drift in events'):
                evaluate.verify(root)
            manifest = evaluate.read(root / 'manifest.json')
            manifest['usage'] = 'train'
            (root / 'manifest.json').write_text(json.dumps(manifest))
            with self.assertRaisesRegex(ValueError, 'evaluation-only'):
                evaluate.verify(root)

    def test_missing_tasks_stay_in_denominator(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'answers.json'
            path.write_text('{"carbon.change":90.73,"wti.negative":0,"weather.freeze":null}')
            self.assertEqual(evaluate.score(evaluate.read(path)), {
                'correct': 1, 'incorrect': 1, 'unanswered': 15, 'total': 17,
            })
            path.write_text('{"carbon.change":90.73,"carbon.change":0}')
            with self.assertRaisesRegex(ValueError, 'duplicate key'):
                evaluate.read(path)

    def test_malformed_submissions_do_not_score(self):
        for candidate in [{'wti.negative': True}, {'unknown': 0}, {'events.missing': []}, []]:
            with self.subTest(candidate=candidate), self.assertRaises(ValueError):
                evaluate.score(candidate)
