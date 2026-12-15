"""Run sampled Dataset Studio development controls against both frozen Rust policies."""

import argparse
from collections import Counter
from datetime import date, timedelta
import hashlib
import json
from pathlib import Path
import random
from statistics import median
import subprocess
from tempfile import TemporaryDirectory

from compare_sampled import BUNDLED, decisions, digest
from evaluate import unique


LINK = 'entity_link_review'
CHANGE = 'change_investigation'
SIZES = (255, 256, 257, 325, 344, 384, 479, 564, 1002, 1461, 4096, 4097, 8192)


def encode(tables):
    return ''.join(json.dumps(table, separators=(',', ':')) + '\n' for table in tables).encode()


def cases():
    """Keep case labels and control transformations outside the trainer input."""
    tables = {}

    def add(name, fields, rows):
        tables[name] = dict(id=len(tables), fields=fields, rows=list(rows))

    for block in (23, 24, 25, 26):
        # Nine exact corroborating blocks, followed only by singletons. The
        # 256-of-257 sample does not change the full-source recurrence check.
        groups = [i // block if i < 9 * block else i for i in range(257)]
        add(f'recurrence_{block}', ['entity', 'credential'],
            ((f'E{i}', f'C{i}') for i in groups))

    link = [(f'E{i // 3}', f'C{i // 3}') for i in range(384)]
    add('corroborated_attributes', ['entity', 'credential'], link)
    add('copy', ['entity', 'credential'], ((a, a) for a, _ in link))
    add('nested_geography', ['district', 'site'],
        ((f'R{i // 8}', f'S{i // 4}') for i in range(384)))
    add('opaque_headers', ['x', 'y'], link)
    add('process_metadata_header', ['entity', 'batch_id'], link)
    add('opaque_process_metadata_value', ['x', 'y'],
        ((f'E{i // 3}', f'v1.{i // 3}') for i in range(384)))
    add('column_permutation', ['credential', 'entity'], ((b, a) for a, b in link))
    add('whitespace', ['entity', 'credential'], ((f' {a}', f'{b} ') for a, b in link))
    add('mixed_case_executor_cap', ['entity', 'credential'],
        ((f'E{i // 26}', f'C{i // 26}') if i < 312 and i % 26 < 13 else
         (f'e{i // 26}', f'c{i // 26}') if i < 312 else (f'U{i}', f'V{i}')
         for i in range(337)))

    # A reimport assigns fresh one-based IDs. The fixture keeps the rows
    # fixed and varies which rows are bound to those IDs.
    add('reimport_original_order', ['entity', 'credential'],
        ((f'E{i // 3}', f'C{i // 3}') for i in range(4097)))
    reordered = list(tables['reimport_original_order']['rows'])
    random.Random(39019).shuffle(reordered)
    add('reimport_reassigned_ids', ['entity', 'credential'], reordered)

    for null in ('NA', ''):
        add('literal_na' if null else 'declared_license_null_tokens',
            ['license', 'credential'],
            ((str(100_000 + i // 3) if i else null,
              'NA' if 24 <= i < 27 else f'C{i // 3}') for i in range(384)))

    def changes(size, categories=('NA', 'EU', 'AP'), time_format='day'):
        for i in range(size):
            start = date(2024, 3, 25) if time_format != 'year' else date(2023, 12, 25)
            day = start + timedelta(days=i % 14)
            period = dict(day=day.isoformat(), month=day.isoformat()[:7], year=str(day.year))
            yield period[time_format], categories[i % 3], f'{i // 14}.{i % 14:02d}'

    for n in SIZES:
        add(f'rows_{n}', ['record_date', 'region', 'amount'], changes(n))
    for mode, cats, granularity in (
        ('numeric_categories', ('0', '1', '2'), 'day'),
        ('dictionary_decoded_categories', ('NA', 'EU', 'AP'), 'day'),
        ('monthly_periods', ('NA', 'EU', 'AP'), 'month'),
        ('annual_periods', ('NA', 'EU', 'AP'), 'year'),
    ):
        add(mode, ['record_date', 'region', 'amount'], changes(384, cats, granularity))
    add('both_lenses', ['record_date', 'region', 'amount', 'entity', 'credential'],
        (tuple(row) + pair for row, pair in zip(changes(384), link, strict=True)))
    return tables


def records(lines, tables):
    rows = [json.loads(line, object_pairs_hook=unique) for line in lines]
    if [row['id'] for row in rows] != [table['id'] for table in tables.values()]:
        raise ValueError('missing, extra or out-of-order probe output')
    return dict(zip(tables, rows, strict=True))


def run(command, tables, payload, path):
    result = subprocess.run(command + ['--diagnostics', path], input=payload,
                            capture_output=True, check=True, timeout=120)
    sidecar = records(path.read_bytes().splitlines(), tables)
    if any(row['schema'] != 'sampled-diagnostics-v1' for row in sidecar.values()):
        raise ValueError('unsupported sampled sidecar schema')
    return result.stdout, sidecar


def admission(receipt):
    stage = receipt['selection']
    return (stage['sample_count'], stage['configurations'], stage['plans'],
            [(c['lens'], c.get('plan_rejection')) for c in stage['candidates']])


def summarize_scores(sidecar):
    distributions = {}
    for lens in (CHANGE, LINK):
        scores = [candidate['score'] for row in sidecar.values()
                  for candidate in row['selection']['candidates']
                  if candidate['lens'] == lens and 'score' in candidate]
        margins = [value['margin'] for value in scores]
        distributions[lens] = dict(
            cases=len(scores),
            logit_min=min((value['logit'] for value in scores), default=None),
            logit_max=max((value['logit'] for value in scores), default=None),
            margin_median=median(margins) if margins else None,
        )
    sweeps = {}
    for offset in (-1, -.5, 0, .5, 1):
        picks = Counter()
        for row in sidecar.values():
            choices = [(c['lens'], c['score']['logit']) for c in row['selection']['candidates']
                       if 'score' in c and c['score']['logit'] > c['score']['cutoff'] + offset]
            action, _ = max(choices, key=lambda pair: pair[1], default=('abstain', None))
            picks[action] += 1
        sweeps[str(offset)] = dict(picks)
    return dict(distributions=distributions, shadow_cutoff_offsets=sweeps)


def evidence_ablation(path, encoded, sidecar):
    # Compare with the same v2 weights, substituting a neutral evidence vector
    # on visible controls only. This measures sensitivity without refitting.
    from research import batch, forward, np

    model = json.loads(path.read_bytes())
    if model['schema'] != 'profile-bottom-k-v2':
        raise ValueError('evidence ablation requires the frozen v2 encoder')
    params = {key: np.asarray(model[key]['weights']).T
              for key in ('columns', 'pairs', 'hidden', 'scorer')}
    params.update({f'{key}_bias': np.asarray(model[key]['bias']) for key in tuple(params)})
    scores = {}
    for name, row in encoded.items():
        scores[name] = {}
        for candidate in sidecar[name]['selection']['candidates']:
            lens = candidate['lens']
            if 'score' not in candidate:
                continue
            observation, = (e['input'] for e in row['examples'] if e['input']['fields']['lens'] == lens)

            def score(features):
                example = dict(input=dict(observation, evidence=features), useful=False)
                return float(forward(params, batch([dict(examples=[example])]))[0])

            original = score(observation['evidence'])
            native = candidate['score']['logit']
            if abs(original - native) > .001:
                raise ValueError(f'native and NumPy logits disagree for {name}/{lens}')
            ablated = score([0.] * len(observation['evidence']))
            scores[name][lens] = dict(native=native, ablated_numpy=ablated,
                                       ablated_delta=ablated - original)
    return scores


def evaluate(trainer, baseline, candidate, ablate=False):
    all_cases = cases()
    excluded = {}
    tables = {}
    expected_sha = {path: digest(path) for path in (trainer, baseline, candidate)}
    for name, payload in all_cases.items():
        n = len(payload['rows'])
        if n > 256:
            tables[name] = payload
            continue
        result = subprocess.run([trainer, 'encode-sampled'], input=encode([payload]),
                                capture_output=True, timeout=120)
        if not result.returncode or result.stdout or b'expected a sampled profile' not in result.stderr:
            raise ValueError(f'expected complete-profile rejection for {name}')
        excluded[name] = n
    payload = encode(tables.values())
    with TemporaryDirectory() as directory:
        tmp = Path(directory)
        output, encoded_receipts = run([trainer, 'encode-sampled'], tables, payload,
                                       tmp / 'encoded.jsonl')
        encoded = records(output.splitlines(), tables)
        policies = {}
        for tag, model in (('v1', baseline), ('v2', candidate)):
            output, receipts = run([trainer, 'evaluate-sampled', '--input', model], tables,
                                   payload, tmp / f'{tag}.jsonl')
            picks = decisions(tables, output)
            if any(admission(encoded_receipts[name]) != admission(receipts[name]) for name in tables):
                raise ValueError('checkpoint changed candidate generation or plan validation')
            policies[tag] = dict(sha256=expected_sha[model], decisions=picks, receipts=receipts,
                                 **summarize_scores(receipts))
    if any(digest(path) != sha for path, sha in expected_sha.items()):
        raise ValueError('trainer or checkpoints changed during development evaluation')

    report = dict(schema='sampled-development-probes-v1', trainer_sha256=expected_sha[trainer],
                  inputs_sha256=hashlib.sha256(payload).hexdigest(),
                  rejected_as_complete_profiles=excluded,
                  per_case={
                      name: dict(full_source_rows=len(table['rows']),
                                 sampled_rows=encoded_receipts[name]['selection']['sample_count'],
                                 proposals=[dict(lens=e['input']['fields']['lens'], roles=e['roles'],
                                                 verified=e['verified'])
                                            for e in encoded[name]['examples']],
                                 encode_receipt=encoded_receipts[name])
                      for name, table in tables.items()
                  }, policies=policies)
    if ablate:
        report['v2_zero_evidence_sensitivity'] = evidence_ablation(
            candidate, encoded, policies['v2']['receipts'],
        )
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--trainer', required=True, type=Path)
    parser.add_argument('--baseline', default=BUNDLED, type=Path)
    parser.add_argument('--candidate', required=True, type=Path)
    parser.add_argument('--ablate-evidence', action='store_true',
                        help='compare v2 with neutral evidence using NumPy for sensitivity only')
    args = parser.parse_args()
    try:
        report = evaluate(args.trainer.resolve(), args.baseline, args.candidate, args.ablate_evidence)
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        parser.error(str(exc))
    print(json.dumps(report, indent=2, allow_nan=False))


if __name__ == '__main__':
    main()
