"""Compare two frozen sampled policies on evaluation-only CSV snapshots."""

import argparse
from contextlib import closing
import hashlib
import json
from pathlib import Path
import sqlite3
import subprocess

import evaluate


BUNDLED = evaluate.ROOT.parents[1] / 'services/api-host/models/analysis-sampled.json'
SAMPLE_ROWS = 256
LENSES = ('change_investigation', 'entity_link_review', 'abstain')


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def snapshots():
    """Use the existing integrity checks. Only send the actual table to the ranker."""
    evaluate.verify()
    manifest = evaluate.read(evaluate.ROOT / 'manifest.json')
    tables, excluded = {}, {}
    with closing(sqlite3.connect(':memory:')) as db:
        for name, meta in sorted(manifest['datasets'].items()):
            if meta['rows'] <= SAMPLE_ROWS:
                excluded[name] = meta['rows']
                continue
            evaluate.load_table(db, evaluate.ROOT, name, meta)
            # load_table checks the identifier and creates a TEXT-only table.
            rows = db.execute(f'SELECT * FROM "{name}" ORDER BY rowid').fetchall()
            tables[name] = dict(id=len(tables), fields=meta['columns'], rows=rows)
    if not tables:
        raise ValueError('no sampled profiles in evaluation set')
    return tables, excluded


def decisions(tables, output):
    """Every snapshot needs one explicit decision, including abstentions."""
    records = output.splitlines()
    if len(records) != len(tables):
        raise ValueError('missing or extra decisions')
    result = {}
    for (name, case), line in zip(tables.items(), records):
        row = json.loads(line, object_pairs_hook=evaluate.unique)
        if (not isinstance(row, dict) or set(row) != {'id', 'lens', 'fields', 'verified'}
                or type(row['id']) is not int or row['id'] != case['id']):
            raise ValueError(f'invalid or out-of-order decision for {name}')
        lens, fields, verified = row['lens'], row['fields'], row['verified']
        if (lens not in LENSES or not isinstance(verified, bool)
                or not isinstance(fields, list)
                or any(field not in case['fields'] for field in fields)
                or len(fields) != len(set(fields))):
            raise ValueError(f'invalid lens, fields or verification for {name}')
        if lens == 'abstain':
            if fields or verified:
                raise ValueError(f'invalid abstention for {name}')
        elif len(fields) < 2:
            raise ValueError(f'incomplete field selection for {name}')
        result[name] = row
    return result


def run(trainer, model, tables, payload, research=False):
    before = digest(model)
    if research:
        from research import predict
        output = predict(trainer, model, payload)
    else:
        output = subprocess.run(
            [trainer, 'evaluate-sampled', '--input', model], input=payload,
            capture_output=True, check=True, timeout=120,
        ).stdout
    if digest(model) != before:
        raise ValueError('checkpoint changed during evaluation')
    choices = decisions(tables, output)
    counts = {lens: sum(r['lens'] == lens for r in choices.values()) for lens in LENSES}
    verified = sum(r['verified'] for r in choices.values())
    return dict(checkpoint_sha256=before, counts=counts, verified=verified,
                runtime='offline_numpy' if research else 'rust',
                unverified=len(tables) - counts['abstain'] - verified, decisions=choices)


def compare(trainer, baseline, candidate, research=False):
    tables, excluded = snapshots()
    payload = ''.join(json.dumps(case) + '\n' for case in tables.values()).encode()
    binary = digest(trainer)
    left = run(trainer, baseline, tables, payload)
    right = run(trainer, candidate, tables, payload, research)
    if digest(trainer) != binary:
        raise ValueError('evaluation binary changed between runs')
    changed = [name for name in tables if left['decisions'][name] != right['decisions'][name]]
    return dict(
        schema='sampled-real-evaluation-v1', manifest_sha256=digest(evaluate.ROOT / 'manifest.json'),
        trainer_sha256=binary, input_sha256=hashlib.sha256(payload).hexdigest(),
        evaluated_rows={name: len(case['rows']) for name, case in tables.items()},
        excluded_complete_profiles=excluded, baseline=left, candidate=right, changed=changed,
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--trainer', required=True, type=Path)
    parser.add_argument('--baseline', default=BUNDLED, type=Path)
    parser.add_argument('--candidate', required=True, type=Path)
    parser.add_argument('--research', action='store_true',
                        help='Evaluate frozen research.json offline without making it installable')
    args = parser.parse_args()
    try:
        report = compare(args.trainer.resolve(), args.baseline, args.candidate, args.research)
    except (ValueError, KeyError, OSError, sqlite3.Error, subprocess.SubprocessError) as exc:
        parser.error(str(exc))
    print(json.dumps(report, indent=2, allow_nan=False))


if __name__ == '__main__':
    main()
