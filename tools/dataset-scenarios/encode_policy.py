"""Recreate the synthetic partitions and export only verified model observations."""
import argparse
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
import hashlib
import json
from pathlib import Path
import subprocess

from scenarios import COUNT, scenario
from truth import answer


def sampled(index):
    original = scenario(index)
    # Keep the same layout and partition. Exercise incomplete samples for
    # small tables and bound the memory of one wide, long-table worker.
    size = max(257, min(original.size, 4097))
    return original if size == original.size else scenario(index, rows=size)


def matches(example, roles, facts):
    if not example['verified']:
        return False
    lens = example['input']['fields']['lens']
    selected = example['roles']
    if lens == 'entity_link_review':
        return (facts.get('repeated_pairs', 0) > 0
                and sorted(selected) == sorted([roles['entity'], roles['code']]))
    if lens != 'change_investigation':
        raise ValueError('unexpected lens')
    return (facts.get('week_distance') == 1
            and min(period['n'] for period in facts['periods']) >= 2
            and selected == [roles['time'], roles['group'], roles['value']])


def encode(index, worker):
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
    examples = [dict(input=e['input'], useful=matches(e, roles, facts))
                for e in result['examples']]
    return dict(seed=index, split=case.split, rows=case.size, examples=examples)


def shard(args):
    trainer, start, stop = args
    with subprocess.Popen([trainer, 'encode-sampled'], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE) as worker:
        lines = [json.dumps(encode(i, worker), separators=(',', ':'), allow_nan=False)
                 for i in range(start, stop)]
        worker.stdin.close()
        if worker.stdout.read() or worker.wait():
            raise ValueError('encoder did not finish cleanly')
    return lines


def generate(trainer, output, workers, count):
    if not 1 <= workers <= 32 or not 1 <= count <= COUNT:
        raise ValueError('invalid worker or scenario count')
    partitions = Counter()
    digest = hashlib.sha256()
    parts = [(trainer, i, min(count, i + 100)) for i in range(0, count, 100)]
    with output.open('xb') as out, ProcessPoolExecutor(workers) as pool:
        for batch in pool.map(shard, parts):
            for line in batch:
                partitions[json.loads(line)['split']] += 1
                data = (line + '\n').encode()
                out.write(data)
                digest.update(data)
            if partitions.total() % 5000 == 0:
                print(partitions.total(), 'profiles processed', flush=True)
    print(json.dumps(dict(partitions=partitions, sha256=digest.hexdigest())))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--trainer', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--workers', type=int, default=4)
    parser.add_argument('--count', type=int, default=COUNT, help='smoke runs only if below 100000')
    args = parser.parse_args()
    generate(args.trainer, args.output, args.workers, args.count)
