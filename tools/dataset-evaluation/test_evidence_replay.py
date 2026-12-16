"""Exercise expiry, identity and publication checks with synthetic captures."""

from copy import deepcopy
import unittest

from evidence_replay import audit


def capture():
    scope = {'dataset': {'source': 'csv', 'id': 'fixture'}, 'revision': 'rev-1'}
    finding = {
        'id': 'finding-1',
        'evidence': ['row-1'],
        'chart': {'marks': [{'evidence': ['row-2', 'row-1']}]},
        'provenance': {'evidence_ids': ['row-1', 'row-2']},
    }
    original = {
        'session_id': 'worker-1',
        'publication_job_ids': ['prior-job', 'job-1'],
        'runs': {'submission-1': {'job_id': 'job-1', 'scope': scope,
                                  'status': 'completed', 'findings': [finding]}},
    }
    replay = deepcopy(original)
    replay['session_id'] = 'worker-2'
    return {
        'before': original,
        'after': replay,
        'expired': [{
            'submission': 'submission-1',
            'row_id': 'row-2',
            'scope': deepcopy(scope),
            'before': {'response': 'evidence', 'value': {'id': 'row-2', 'values': ['fixture']}},
            'after': {'response': 'evidence_unavailable',
                      'value': {'reason': 'source_expired_or_removed', 'row_id': 'row-2',
                                'revision': 'rev-1'}},
        }],
    }


class EvidenceReplayTests(unittest.TestCase):
    def test_matches_the_complete_inventory_even_if_returned_in_a_different_order(self):
        value = capture()
        value['after']['publication_job_ids'].reverse()
        self.assertEqual(audit(value), {'replayed_submissions': 1, 'additional_publications': 0,
                                       'expired_references_checked': 1})

    def test_additional_publication_is_detected_even_if_latest_and_replay_did_not_change(self):
        for duplicate in ('job-1', 'new-job-id'):
            with self.subTest(duplicate=duplicate):
                value = capture()
                value['after']['publication_job_ids'].append(duplicate)
                with self.assertRaisesRegex(ValueError, 'additional publications'):
                    audit(value)
        value = capture()
        value['after']['publication_job_ids'].remove('prior-job')
        with self.assertRaisesRegex(ValueError, 'published jobs missing'):
            audit(value)

    def test_chart_only_citation_change_and_conflicting_provenance_are_detected(self):
        value = capture()
        finding = value['after']['runs']['submission-1']['findings'][0]
        finding['chart']['marks'][0]['evidence'][0] = 'other-row'
        with self.assertRaisesRegex(ValueError, 'citations disagree'):
            audit(value)
        finding['provenance']['evidence_ids'][1] = 'other-row'
        with self.assertRaisesRegex(ValueError, 'evidence IDs changed'):
            audit(value)

    def test_replay_requires_a_new_session_and_an_original_submission(self):
        value = capture()
        value['after']['session_id'] = value['before']['session_id']
        with self.assertRaisesRegex(ValueError, 'distinct observed backend sessions'):
            audit(value)
        value = capture()
        value['after']['runs'].clear()
        with self.assertRaisesRegex(ValueError, 'submissions must match'):
            audit(value)

    def test_expiry_must_be_a_previously_resolvable_citation_from_the_pinned_source(self):
        value = capture()
        value['expired'][0]['row_id'] = 'never-cited'
        with self.assertRaisesRegex(ValueError, 'must be cited'):
            audit(value)
        value = capture()
        value['expired'][0]['before']['value']['id'] = 'other-row'
        with self.assertRaisesRegex(ValueError, 'first resolve to the cited row'):
            audit(value)
        value = capture()
        value['expired'][0]['scope']['dataset']['id'] = 'another-source'
        with self.assertRaisesRegex(ValueError, 'must pin the original source'):
            audit(value)

    def test_expiry_rejects_substitution_wrong_revision_and_missing_observations(self):
        for substitution in ({'row': {'id': 'substitute-row'}}, {'revision': 'newer-revision'},
                             {'reason': 'row_missing'}, {'row_id': 'other-row'}):
            with self.subTest(substitution=substitution):
                value = capture()
                value['expired'][0]['after']['value'].update(substitution)
                with self.assertRaisesRegex(ValueError, 'original row and revision'):
                    audit(value)
        value = capture()
        value['expired'][0]['after'] = {'status': 404}
        with self.assertRaisesRegex(ValueError, 'original row and revision'):
            audit(value)
        value = capture()
        value['expired'].clear()
        with self.assertRaisesRegex(ValueError, 'observed source expiry is required'):
            audit(value)


if __name__ == '__main__':
    unittest.main()
