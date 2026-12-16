"""Audit captured Dataset Studio submission replay and expired evidence.

Supply one JSON file with `before`, `after`, and `expired` entries. Each
snapshot contains a `session_id` observed from the backend process, the complete
`publication_job_ids` inventory for the isolated review context, and `runs`
mapping the original request IDs to the AnalysisRun objects returned by the
original and replayed submissions. Capture the inventory from storage and
include older publications, including any replacements.

Each `expired` entry contains a `submission` label, the evidence request's
`scope` and `row_id`, and the raw `before` and `after` AnalysisResponse payloads
observed for that request. Capture availability before source expiry or removal.
"""

import argparse
from collections import Counter
import json
from pathlib import Path
import sys

from evaluate import unique


def require(condition, message):
    if not condition:
        raise ValueError(message)


def identifier(value):
    return isinstance(value, str) and bool(value.strip())


def ids(values):
    require(isinstance(values, list) and all(map(identifier, values)), 'invalid identifier list')
    return values


def evidence_ids(finding):
    citations = list(ids(finding.get('evidence', [])))
    if (chart := finding.get('chart')) is not None:
        for mark in chart['marks']:
            citations.extend(ids(mark.get('evidence', [])))
    collected = list(dict.fromkeys(citations))
    if (provenance := finding.get('provenance')) is not None and 'evidence_ids' in provenance:
        require(provenance['evidence_ids'] == collected,
                'finding citations disagree with stored provenance')
    return collected


def finding_citations(run):
    findings = run['findings']
    require(isinstance(findings, list) and findings, 'committed findings are required')
    return [(finding.get('id'), evidence_ids(finding)) for finding in findings]


def audit(capture):
    before, after = capture['before'], capture['after']
    original, replayed = before['runs'], after['runs']
    require(all(identifier(snapshot['session_id']) for snapshot in (before, after))
            and before['session_id'] != after['session_id'],
            'distinct observed backend sessions are required')
    require(isinstance(original, dict) and isinstance(replayed, dict)
            and original and original.keys() == replayed.keys() and all(map(identifier, original)),
            'replayed submissions must match the nonempty committed submission set')

    inventory = Counter(ids(before['publication_job_ids']))
    current = Counter(ids(after['publication_job_ids']))
    require(not (current - inventory), 'additional publications after replay')
    require(not (inventory - current), 'published jobs missing after replay')

    cited_rows = {}
    for submission, previous in original.items():
        restored = replayed[submission]
        job_id = previous['job_id']
        revision = previous['scope']['revision']
        require(identifier(job_id) and identifier(revision) and bool(previous['scope']['dataset'])
                and inventory[job_id] == 1 and previous['status'] == restored['status'] == 'completed',
                'submission needs one committed publication in the inventory')
        require(restored['job_id'] == job_id and restored['scope'] == previous['scope'],
                'replayed job or pinned source scope changed')
        citations = finding_citations(previous)
        require(citations == finding_citations(restored), 'finding or evidence IDs changed during replay')
        cited_rows[submission] = {row_id for _, references in citations for row_id in references}

    expired = capture['expired']
    require(isinstance(expired, list) and expired, 'an observed source expiry is required')
    checked = set()
    for observation in expired:
        submission, row_id = observation['submission'], observation['row_id']
        require(row_id in cited_rows.get(submission, ()),
                'expired evidence must be cited by the committed submission')
        pinned = original[submission]['scope']
        require(all(observation['scope'][key] == pinned[key] for key in ('dataset', 'revision')),
                'expired evidence request must pin the original source and revision')
        available = observation['before']
        require(available.get('response') == 'evidence' and available['value']['id'] == row_id,
                'expired evidence must first resolve to the cited row')
        require(observation['after'] == {
            'response': 'evidence_unavailable',
            'value': {'reason': 'source_expired_or_removed', 'row_id': row_id,
                      'revision': pinned['revision']},
        }, 'expired evidence must be unavailable for the original row and revision')
        checked.add((submission, row_id))

    return {
        'replayed_submissions': len(original),
        'additional_publications': 0,
        'expired_references_checked': len(checked),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('capture', type=Path, help='JSON containing the observed replay snapshots')
    args = parser.parse_args()
    try:
        capture = json.loads(args.capture.read_bytes(), object_pairs_hook=unique)
        report = audit(capture)
    except (KeyError, TypeError, AttributeError, OSError, ValueError) as error:
        print(f'Evidence replay audit failed: {error}', file=sys.stderr)
        return 1
    print(json.dumps(report, sort_keys=True))
    return 0


if __name__ == '__main__':
    sys.exit(main())
