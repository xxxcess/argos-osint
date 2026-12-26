"""Recreate the synthetic partitions and export only verified model observations."""
import argparse
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from dataclasses import replace
import hashlib
import json
from pathlib import Path
import subprocess

from scenarios import COUNT, scenario
from truth import answer

LENSES = ('change_investigation', 'entity_link_review')


def sampled(index):
    original = scenario(index)
    # Keep the same layout and partition. Exercise incomplete samples for
    # small tables and bound the memory of one wide, long-table worker.
    size = max(257, min(original.size, 4097))
    # The row limit does not affect the seeded schema or RNG sequence.
    return original if size == original.size else replace(original, size=size)


def expected_roles(lens, roles, facts):
    """Oracle opportunity independent of proposal generation or verification."""
    if lens == 'entity_link_review':
        if facts.get('repeated_pairs', 0) > 0:
            return sorted([roles['entity'], roles['code']])
        return None
    if lens != 'change_investigation':
        raise ValueError('unexpected lens')
    if facts.get('week_distance') == 1 and min(period['n'] for period in facts['periods']) >= 2:
        return [roles['time'], roles['group'], roles['value']]
    return None


def matches_roles(example, lens, expected):
    if example['input']['fields']['lens'] != lens or expected is None:
        return False
    selected = example['roles']
    return (sorted(selected) if lens == 'entity_link_review' else selected) == expected


def matches(example, roles, facts):
    lens = example['input']['fields']['lens']
    return example['verified'] and matches_roles(example, lens, expected_roles(lens, roles, facts))


def encode(index, worker, stats):
    case = sampled(index)
    rows = list(case.rows())
    payload = dict(id=index, fields=case.columns, rows=[[str(v) for v in row] for row in rows])
    worker.stdin.write(json.dumps(payload, separators=(',', ':')).encode() + b'\n')
    worker.stdin.flush()
    facts = answer(case, rows)
    result = json.loads(worker.stdout.readline())
    if result['id'] != index:
        raise ValueError('misaligned observation')
    roles = {r: h for r, _, h in case.fields}
    for lens in LENSES:
        expected = expected_roles(lens, roles, facts)
        if expected is None:
            continue
        right_roles = [e for e in result['examples'] if matches_roles(e, lens, expected)]
        stats[case.split, lens, 'oracle_opportunities'] += 1
        stats[case.split, lens, 'matching_encoded_proposals'] += bool(right_roles)
        stats[case.split, lens, 'matching_verified_proposals'] += any(e['verified'] for e in right_roles)
    examples = [dict(input=e['input'], useful=matches(e, roles, facts))
                for e in result['examples']]
    return dict(seed=index, split=case.split, rows=case.size, examples=examples)


def shard(args):
    trainer, start, stop = args
    stats = Counter()
    with subprocess.Popen([trainer, 'encode-sampled'], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE) as worker:
        lines = [json.dumps(encode(i, worker, stats), separators=(',', ':'), allow_nan=False)
                 for i in range(start, stop)]
        worker.stdin.close()
        if worker.stdout.read() or worker.wait():
            raise ValueError('encoder did not finish cleanly')
    return lines, stats


def generate(trainer, output, workers, count, admission_report=None):
    if not 1 <= workers <= 32 or not 1 <= count <= COUNT:
        raise ValueError('invalid worker or scenario count')
    partitions = Counter()
    admission = Counter()
    digest = hashlib.sha256()
    parts = [(trainer, i, min(count, i + 100)) for i in range(0, count, 100)]
    with output.open('xb') as out, ProcessPoolExecutor(workers) as pool:
        for batch, stats in pool.map(shard, parts):
            admission.update(stats)
            for line in batch:
                partitions[json.loads(line)['split']] += 1
                data = (line + '\n').encode()
                out.write(data)
                digest.update(data)
            if partitions.total() % 5000 == 0:
                print(partitions.total(), 'profiles processed', flush=True)
    print(json.dumps(dict(partitions=partitions, sha256=digest.hexdigest())))
    if admission_report is not None:
        denominators = {
            split: {lens: {metric: admission[split, lens, metric] for metric in (
                'oracle_opportunities', 'matching_encoded_proposals', 'matching_verified_proposals',
            )} for lens in LENSES} for split in partitions
        }
        report = dict(schema='synthetic-sampled-admission-v1', fixtures_sha256=digest.hexdigest(),
                      partitions=partitions, denominators=denominators)
        with admission_report.open('x', encoding='utf-8') as stream:
            json.dump(report, stream, indent=2, allow_nan=False)
            stream.write('\n')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--trainer', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--admission-report', type=Path,
                        help='Write synthetic oracle denominators alongside the unchanged export')
    parser.add_argument('--workers', type=int, default=4)
    parser.add_argument('--count', type=int, default=COUNT, help='smoke runs only if below 100000')
    args = parser.parse_args()
    generate(args.trainer, args.output, args.workers, args.count, args.admission_report)
