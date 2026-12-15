"""Compare two frozen sampled policies on evaluation-only CSV snapshots."""

import argparse
from contextlib import closing
import hashlib
import json
from pathlib import Path
import sqlite3
import subprocess
import tempfile

import evaluate


BUNDLED = evaluate.ROOT.parents[1] / 'services/api-host/models/analysis-sampled.json'
SAMPLE_ROWS = 256
LENSES = ('change_investigation', 'entity_link_review', 'abstain')
LEGACY_REPORT = evaluate.ROOT.parent / 'dataset-scenarios/checkpoints/sampled-v2/real.json'
LEGACY_SOURCE = 'db11330fd606c9a3410dd658e207d706ea8770e1'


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


def diagnostics_by_table(tables, sidecar, mode):
    """Reject partial, mismatched or unreconciled Rust diagnostics."""
    lines = sidecar.read_text().splitlines()
    if len(lines) != len(tables):
        raise ValueError('missing or extra diagnostics')
    records = {}
    for (name, case), line in zip(tables.items(), lines):
        row = json.loads(line, object_pairs_hook=evaluate.unique)
        if (row['schema'] != 'sampled-diagnostics-v1' or row['mode'] != mode
                or type(row['id']) is not int or row['id'] != case['id']):
            raise ValueError(f'invalid diagnostics for {name}')
        selection = row['selection']
        funnel = tuple(selection[key] for key in
                       ('configurations', 'plans', 'observations', 'score_calls',
                        'scores', 'above_threshold'))
        attempts = row['verification_attempts']
        if (any(type(count) is not int for count in (*funnel, row['verification_calls']))
                or not 2 >= funnel[0] >= funnel[1] >= funnel[2] >= funnel[3]
                >= funnel[4] >= funnel[5] >= 0
                or len(selection['candidates']) != funnel[0]
                or row['verification_calls'] != len(attempts)
                or not 0 <= row['verification_calls'] <= (funnel[2] if mode == 'encode'
                                                         else funnel[5])
                or any(attempt['status'] not in ('passed', 'failed') for attempt in attempts)):
            raise ValueError(f'inconsistent diagnostics funnel for {name}')
        records[name] = row
    return records


def native_command(command, payload, sidecar=None, check_parity=False):
    args = command if sidecar is None else [*command, '--diagnostics', sidecar]
    output = subprocess.run(args, input=payload, capture_output=True, check=True,
                            timeout=120).stdout
    if check_parity and sidecar is not None and output != native_command(command, payload):
        raise ValueError('decision or proposal stream changed with diagnostics enabled')
    return output


def run(trainer, model, tables, payload, research=False, diagnostics=False, check_parity=False):
    before = digest(model)
    records = None
    with tempfile.TemporaryDirectory() as tmp:
        sidecar = Path(tmp) / 'diagnostics.jsonl' if diagnostics else None
        research_scores = [] if diagnostics and research else None
        if research:
            from research import predict
            output = predict(trainer, model, payload, sidecar, research_scores)
        else:
            output = native_command([trainer, 'evaluate-sampled', '--input', model],
                                    payload, sidecar, check_parity)
        if sidecar is not None:
            records = diagnostics_by_table(tables, sidecar, 'encode' if research else 'evaluate')
    if digest(model) != before:
        raise ValueError('checkpoint changed during evaluation')
    choices = decisions(tables, output)
    counts = {lens: sum(r['lens'] == lens for r in choices.values()) for lens in LENSES}
    verified = sum(r['verified'] for r in choices.values())
    result = dict(checkpoint_sha256=before, counts=counts, verified=verified,
                  runtime='offline_numpy' if research else 'rust',
                  unverified=len(tables) - counts['abstain'] - verified, decisions=choices)
    if records is not None:
        result['verification_pass_rate'] = (
            verified / (len(tables) - counts['abstain']) if counts['abstain'] != len(tables)
            else None
        )
        if research:
            result['encoder_diagnostics'] = records
            result['research_scores'] = research_scores
        else:
            for name, row in records.items():
                choice = choices[name]
                expected = ('not_run' if choice['lens'] == 'abstain'
                            else 'passed' if choice['verified'] else 'failed')
                selected = None if choice['lens'] == 'abstain' else choice['lens']
                loaded = row['loaded_model']
                if (row['selection']['selected_lens'] != selected
                        or row['selected_verification'] != expected
                        or not isinstance(loaded, str) or loaded.split(':')[-1] != before):
                    raise ValueError(f'diagnostic and decision mismatch for {name}')
            result['diagnostics'] = records
            result['funnel'] = {
                key: sum(row['selection'][key] for row in records.values())
                for key in ('configurations', 'plans', 'observations', 'score_calls',
                            'scores', 'above_threshold')
            }
            result['funnel']['verification_calls'] = sum(
                row['verification_calls'] for row in records.values())
    return result


def compare(trainer, baseline, candidate, research=False, diagnostics=False,
            legacy_regression=False, source_commit=None, build_mode=None, source_patched=False):
    if legacy_regression and research:
        raise ValueError('legacy regression requires both native models')
    tables, excluded = snapshots()
    payload = ''.join(json.dumps(case) + '\n' for case in tables.values()).encode()
    manifest = digest(evaluate.ROOT / 'manifest.json')
    input_digest = hashlib.sha256(payload).hexdigest()
    binary = digest(trainer)
    legacy = evaluate.read(LEGACY_REPORT) if legacy_regression else None
    if legacy is not None:
        if (manifest != legacy['manifest_sha256'] or input_digest != legacy['input_sha256']
                or digest(baseline) != legacy['baseline']['checkpoint_sha256']
                or digest(candidate) != legacy['candidate']['checkpoint_sha256']):
            raise ValueError('legacy input, manifest or checkpoint identity changed')
    diagnostics = diagnostics or legacy_regression
    left = run(trainer, baseline, tables, payload, False, diagnostics, legacy_regression)
    right = run(trainer, candidate, tables, payload, research, diagnostics, legacy_regression)
    if legacy is not None:
        encodings = verify_legacy(trainer, tables, payload, legacy, left, right)
    if digest(trainer) != binary:
        raise ValueError('evaluation binary changed between runs')
    changed = [name for name in tables if left['decisions'][name] != right['decisions'][name]]
    report = dict(
        schema='sampled-real-evaluation-v2' if diagnostics else 'sampled-real-evaluation-v1',
        manifest_sha256=manifest, trainer_sha256=binary, input_sha256=input_digest,
        evaluated_rows={name: len(case['rows']) for name, case in tables.items()},
        excluded_complete_profiles=excluded, baseline=left, candidate=right, changed=changed,
    )
    if diagnostics:
        report['trainer_provenance'] = dict(declared_source_base=source_commit,
                                            declared_source_patched=source_patched,
                                            declared_build_mode=build_mode)
        report['qualification'] = 'legacy_development_only'
        report['evaluated_sampled_tables'] = len(tables)
    if legacy is not None:
        report['legacy_regression'] = dict(
            audited_source_commit=LEGACY_SOURCE, recorded_binary_sha256=legacy['trainer_sha256'],
            exact_binary=binary == legacy['trainer_sha256'], diagnostics_output_parity=True,
            encodings=encodings,
        )
    return report


def verify_legacy(trainer, tables, payload, legacy, baseline, candidate):
    with tempfile.TemporaryDirectory() as tmp:
        sidecar = Path(tmp) / 'encoding.jsonl'
        stdout = native_command([trainer, 'encode-sampled'], payload, sidecar, check_parity=True)
        encoded = [json.loads(line, object_pairs_hook=evaluate.unique)
                   for line in stdout.splitlines()]
        expected = [dict(id=case['id'], examples=[]) for case in tables.values()]
        if encoded != expected:
            raise ValueError('legacy admission changed: expected empty proposals')
        encodings = diagnostics_by_table(tables, sidecar, 'encode')
    for tag, run_result in (('baseline', baseline), ('candidate', candidate)):
        if run_result['decisions'] != legacy[tag]['decisions']:
            raise ValueError(f'legacy {tag} decisions changed')
    for records in (encodings, baseline['diagnostics'], candidate['diagnostics']):
        for name, row in records.items():
            selection = row['selection']
            if (selection['stage'] != 'no_configuration' or selection['configurations'] != 0
                    or selection['score_calls'] != 0 or row['verification_calls'] != 0
                    or row['selected_verification'] != 'not_run'):
                raise ValueError(f'legacy terminal stage or accesses changed for {name}')
    return encodings


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--trainer', required=True, type=Path)
    parser.add_argument('--baseline', default=BUNDLED, type=Path)
    parser.add_argument('--candidate', required=True, type=Path)
    parser.add_argument('--research', action='store_true',
                        help='Evaluate frozen research.json offline without making it installable')
    parser.add_argument('--diagnostics', action='store_true', help='Include versioned stage receipts')
    parser.add_argument('--legacy-regression', action='store_true',
                        help='Verify frozen input and checkpoint hashes, decisions and zero calls')
    parser.add_argument('--source-commit', help='Record the declared base revision of the trainer')
    parser.add_argument('--source-patched', action='store_true',
                        help='Mark a trainer built from local changes over the base revision')
    parser.add_argument('--build-mode', choices=('debug', 'release'),
                        help='Record the declared trainer build mode')
    args = parser.parse_args()
    try:
        report = compare(args.trainer.resolve(), args.baseline, args.candidate, args.research,
                         args.diagnostics, args.legacy_regression, args.source_commit,
                         args.build_mode, args.source_patched)
    except (ValueError, KeyError, OSError, sqlite3.Error, subprocess.SubprocessError) as exc:
        parser.error(str(exc))
    print(json.dumps(report, indent=2, allow_nan=False))


if __name__ == '__main__':
    main()
