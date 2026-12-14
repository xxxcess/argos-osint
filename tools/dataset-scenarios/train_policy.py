"""Fit a frozen research checkpoint. Export installable JSON only after qualification."""
import argparse
from collections import Counter
import hashlib
import json
import math
from pathlib import Path
import subprocess
import sys

import numpy as np

from encode_policy import sampled
from scenarios import VERSION

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'bbk-trainer' / 'neural'))
from sampled_policy import batch, fit, forward, LENSES

PARTITIONS = {'train': 80_000, 'calibration': 10_000, 'test': 10_000}


def validate(row, index):
    case = sampled(index)
    if (set(row) != {'seed', 'rows', 'split', 'examples'} or row['seed'] != index
            or row['split'] != case.split or row['rows'] != case.size):
        raise ValueError(f'unexpected case or split at {index}')
    seen = set()
    for item in row['examples']:
        observation = item['input']
        fields = observation['fields']
        lens = fields['lens']
        if (set(item) != {'input', 'useful'} or type(item['useful']) != bool
                or set(observation) != {'fields', 'context', 'evidence'}
                or len(observation['evidence']) != 8 or not fields['eligible']
                or lens not in LENSES or lens in seen or len(observation['context']) != 5
                or not math.isclose(observation['context'][0], 256 / case.size, rel_tol=1e-6)):
            raise ValueError(f'invalid proposal at {index}')
        seen.add(lens)
    return case.split


def read(path):
    data = {name: [] for name in PARTITIONS}
    digest = hashlib.sha256()
    with path.open('rb') as stream:
        for index, line in enumerate(stream):
            digest.update(line)
            row = json.loads(line)
            split = validate(row, index)
            data[split].append(row)
    if {name: len(rows) for name, rows in data.items()} != PARTITIONS:
        raise ValueError('expected the complete 100,000-case export')
    return data, digest.hexdigest()


def evaluate(cases, scores, threshold):
    scores = iter(scores)
    useful = [0, 0]
    unsupported = available = 0
    probes = {}
    for case in cases:
        available += any(e['useful'] for e in case['examples'])
        choices = []
        for item in case['examples']:
            score = float(next(scores))
            if not math.isfinite(score):
                raise ValueError('invalid score')
            index = LENSES.index(item['input']['fields']['lens'])
            probes.setdefault((index, item['useful']), dict(observation=item['input'], logit=score))
            if score > threshold[index]:
                choices.append((score, index, item['useful']))
        if choices:
            _, index, ok = max(choices, key=lambda choice: choice[0])
            useful[index] += ok
            unsupported += not ok
    return dict(available=available, useful=useful, unsupported=unsupported,
                abstained=len(cases) - sum(useful) - unsupported), list(probes.values())


def gates(result, probes, threshold):
    return dict(zero_unsupported=result['unsupported'] == 0,
                both_lenses=min(result['useful']) >= 10,
                coverage=sum(result['useful']) >= .70 * result['available'],
                probe_coverage=len(probes) == 4, threshold=all(1 <= value <= 20 for value in threshold))


def write(path, payload):
    path.write_text(json.dumps(payload, indent=2, allow_nan=False) + '\n', encoding='utf-8')
    return hashlib.sha256(path.read_bytes()).hexdigest()


def training_targets(cases):
    """Avoid rewarding a lucky column choice between equivalent measures.

    Retain the original grading labels in every partition. Only fitting uses
    the conservative target. Calibration and evaluation still give full
    credit for selecting the intended measure.
    """
    targets = []
    ambiguous = 0
    for case in cases:
        examples = []
        for item in case['examples']:
            observation = item['input']
            if (item['useful'] and observation['fields']['lens'] == 'change_investigation'
                    and observation['evidence'][7] == 1):
                item = dict(item, useful=False)
                ambiguous += 1
            examples.append(item)
        targets.append(dict(examples=examples))
    return targets, ambiguous


def train(path, out, trainer):
    data, digest = read(path)
    out.mkdir(parents=True, exist_ok=False)
    targets, ambiguous = training_targets(data['train'])
    counts = Counter((item['input']['fields']['lens'], item['useful'])
                     for row in targets for item in row['examples'])
    params = fit(targets, batch_size=2048)
    cal = batch(data['calibration'])
    logits = forward(params, cal)
    threshold = []
    for i in range(len(LENSES)):
        negatives = logits[(cal[2][:, 5+i] == 1) & (cal[-1] == 0)]
        if not len(negatives) or not np.isfinite(negatives).all():
            raise ValueError('missing valid negative controls')
        threshold.append(max(1., float(negatives.max()) + .5))
    # This file has no runtime schema and cannot be selected in Embedded.
    frozen = dict(generator=VERSION, fixtures_sha256=digest, threshold=threshold,
                  parameters={key: value.tolist() for key, value in params.items()})
    checkpoint = write(out / 'research.json', frozen)
    result, probes = evaluate(data['test'], forward(params, batch(data['test'])), threshold)
    checks = gates(result, probes, threshold)
    available_by_lens = Counter(e['input']['fields']['lens'] for case in data['test']
                                for e in case['examples'] if e['useful'])
    conditional = {}
    for lens, useful in zip(LENSES, result['useful'], strict=True):
        available = available_by_lens[lens]
        conditional[lens] = dict(useful=useful, available=available,
                                 recall=useful / available if available else None)
    report = dict(generator=VERSION, partitions=PARTITIONS, fixtures_sha256=digest,
                  research_sha256=checkpoint, threshold=threshold, test=result,
                  ambiguous_training_positives=ambiguous,
                  training_cases_with_proposals=sum(bool(c['examples']) for c in data['train']),
                  training_examples={f'{lens}_{ok}': n for (lens, ok), n in sorted(counts.items())},
                  conditional_test_selection=conditional, checks=checks, qualified=False)
    if all(checks.values()):
        artifact = dict(schema='profile-bottom-k-v2', sample_rows=256, fixtures_sha256=digest,
                        training_cases=len(data['train']), held_out_cases=len(data['test']),
                        useful=result['useful'], unsupported=result['unsupported'],
                        available=result['available'], threshold=threshold[0],
                        link_threshold=threshold[1], probes=probes)
        for key in ('columns', 'pairs', 'hidden', 'scorer'):
            artifact[key] = dict(weights=params[key].T.tolist(), bias=params[key + '_bias'].tolist())
        pending = out / 'validating.json'
        try:
            candidate = write(pending, artifact)
            subprocess.run([trainer, 'validate-sampled-policy', '--input', pending,
                            '--replay', path], check=True)
            pending.rename(out / 'candidate.json')
            report.update(qualified=True, candidate_sha256=candidate)
        finally:
            pending.unlink(missing_ok=True)
    write(out / 'qualification.json', report)
    print(json.dumps(report))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--trainer', type=Path, required=True)
    parser.add_argument('--cases', type=Path, required=True)
    parser.add_argument('--out', type=Path, required=True)
    args = parser.parse_args()
    train(args.cases, args.out, args.trainer)
