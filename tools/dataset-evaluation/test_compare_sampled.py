"""Exercise the comparison contract without model access to the holdout."""

import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import compare_sampled as comparison


class ComparisonTests(unittest.TestCase):
    def test_frozen_denominators_and_model_inputs(self):
        tables, excluded = comparison.snapshots()
        self.assertEqual(excluded, {'events': 168})
        self.assertEqual(len(tables), 7)
        self.assertEqual(sum(len(t['rows']) for t in tables.values()), 4500)
        for i, table in enumerate(tables.values()):
            self.assertEqual(set(table), {'id', 'fields', 'rows'})
            self.assertEqual(table['id'], i)
            self.assertGreater(len(table['rows']), 256)
            self.assertTrue(all(len(row) == len(table['fields']) for row in table['rows']))
        payload = ''.join(json.dumps(case) + '\n' for case in tables.values()).encode()
        self.assertEqual(hashlib.sha256(payload).hexdigest(),
                         '71a3e43cc8778765c638d008fe0bc5aa64d3461e7a923a34580f735f6d225c1f')

    def test_same_budget_and_separate_abstentions(self):
        tables = {name: dict(id=i, fields=['a', 'b'], rows=[['x', 'y']] * 257)
                  for i, name in enumerate(('first', 'second'))}
        abstain = dict(id=0, lens='abstain', fields=[], verified=False)
        failed = dict(id=1, lens='entity_link_review', fields=['a', 'b'], verified=False)
        def response(second):
            data = '\n'.join(map(json.dumps, [abstain, second]))
            return subprocess.CompletedProcess([], 0, stdout=data.encode())

        with tempfile.TemporaryDirectory() as tmp:
            trainer, baseline, candidate = [Path(tmp) / n for n in ('trainer', 'base', 'new')]
            for path in (trainer, baseline, candidate):
                path.write_text(path.name)
            with patch.object(comparison, 'snapshots', return_value=(tables, {})), \
                    patch.object(subprocess, 'run', side_effect=[
                        response(failed), response(dict(failed, verified=True))]) as run:
                report = comparison.compare(trainer, baseline, candidate)
        left, right = run.call_args_list
        self.assertEqual(left.args[0], [trainer, 'evaluate-sampled', '--input', baseline])
        self.assertEqual(right.args[0][-1], candidate)
        self.assertEqual(left.kwargs['input'], right.kwargs['input'])
        self.assertEqual(report['changed'], ['second'])
        self.assertEqual(report['baseline']['unverified'], 1)
        self.assertEqual(report['candidate']['verified'], 1)
        self.assertEqual(report['candidate']['unverified'], 0)
        self.assertEqual(report['candidate']['counts']['abstain'], 1)

    def test_malformed_or_incomplete_replies_fail(self):
        case = {'test': dict(id=0, fields=['a', 'b'])}
        row = dict(id=0, lens='entity_link_review', fields=['a', 'b'], verified=True)
        for change in [dict(id=1), dict(id=False), dict(lens='unknown'), dict(verified=1),
                       dict(fields=['a', 'a']), dict(fields=['b', 'c']), dict(fields=[]),
                       dict(lens='abstain'), dict(lens='abstain', fields=[])]:
            with self.subTest(change=change), self.assertRaises(ValueError):
                comparison.decisions(case, json.dumps(dict(row, **change)))
        with self.assertRaises(ValueError):
            comparison.decisions(case, '')
        with self.assertRaises(ValueError):
            comparison.decisions(case, '\n'.join([json.dumps(row)] * 2))

    def test_diagnostics_require_complete_reconciled_funnel(self):
        tables = {'example': dict(id=0)}
        selection = dict(configurations=0, plans=0, observations=0, score_calls=0,
                         scores=0, above_threshold=0, candidates=[])
        receipt = dict(schema='sampled-diagnostics-v1', id=0, mode='evaluate',
                       verification_calls=0, verification_attempts=[], selection=selection)
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'stages.jsonl'
            path.write_text(json.dumps(receipt))
            self.assertEqual(comparison.diagnostics_by_table(tables, path, 'evaluate'),
                             {'example': receipt})
            selection['score_calls'] = 1
            path.write_text(json.dumps(receipt))
            with self.assertRaisesRegex(ValueError, 'inconsistent diagnostics funnel'):
                comparison.diagnostics_by_table(tables, path, 'evaluate')
            path.write_text('')
            with self.assertRaisesRegex(ValueError, 'missing or extra diagnostics'):
                comparison.diagnostics_by_table(tables, path, 'evaluate')

    def test_opt_in_parity_detects_changed_output(self):
        def response(stdout):
            return subprocess.CompletedProcess([], 0, stdout=stdout)

        with patch.object(subprocess, 'run', side_effect=[response(b'a'), response(b'b')]):
            with self.assertRaisesRegex(ValueError, 'stream changed'):
                comparison.native_command(['trainer', 'encode-sampled'], b'input',
                                          Path('sidecar.jsonl'), check_parity=True)
