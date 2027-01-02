"""Evaluate five BBK inference paths on a fresh paired V4 board and search schedule."""
import argparse
import os
import random
from pathlib import Path
import subprocess
import sys
import time

import board
import board_select

ARMS = ('moe', 'layered', 'selective', 'local', 'parallel')
MATCH_SEED = 827391
SEARCH = dict(board.SEARCH, seed=279013)
WORKER = Path(__file__).resolve().with_name('parallel_board_worker.py')


def evaluate(trainer, source, output, arm):
    worker = board.NEURAL / 'runner.py'
    if arm == 'selective':
        worker = board_select.WORKER
    if arm in ('local', 'parallel'):
        worker = WORKER
    checkpoint = source / ('moe.pt' if arm == 'moe' else 'layered.pt')
    output.mkdir(exist_ok=True, parents=True)
    for task, args in (
        ('matches', ['benchmark-neural', '--pairs', str(board.PAIRS), '--seed', str(MATCH_SEED),
                     '--mode-suite', 'all']),
        ('search', ['discovery-v2-benchmark', '--games', str(SEARCH['games']),
                    '--seed', str(SEARCH['seed']), '--budget', str(SEARCH['budget'])]),
    ):
        path = output / f'{arm}-{task}.json'
        env = dict(os.environ, BOARD_ACTIVATION=str(path.with_suffix('.activation.json')),
                   BOARD_PATH=arm, BOARD_TASK=task)
        cmd = [str(trainer), *args, '--variant', board.bench.VARIANT, '--python', sys.executable,
               '--worker', str(worker), '--checkpoint', str(checkpoint)]
        with path.open('w') as stream:
            subprocess.run(cmd, stdout=stream, check=True, timeout=600, env=env)


def probe(source, output):
    """Interleave model order on the same visible sequences, excluding worker IPC."""
    import torch
    from parallel_board_worker import Policy

    board.runner.configure_torch()
    models = {a: board_select.load(source / ('moe.pt' if a == 'moe' else 'layered.pt'),
                                  a == 'selective') for a in ARMS}
    workers = {a: Policy(models[a], a, False) for a in ('local', 'parallel')}
    states = {a: {} for a in ARMS}
    times = {mode: {a: [] for a in ARMS} for mode in board.MODES}

    def choose(a, row):
        if a in workers:
            return workers[a].pick(row)
        key = board.runner.unit_key(row)
        frame = board_select.Frame(*(v.unsqueeze(0) for v in board_select.build_frame(row)))
        if a == 'selective':
            models[a].scorer.count = len(row['actions'])
        logits, states[a][key] = models[a](frame, 1, states[a].get(key))
        return int(logits.argmax())

    with torch.inference_mode(), (source / 'probe.jsonl').open() as stream:
        for index, row in enumerate(board.runner.decision_rows(stream)):
            row.pop('teacher')
            group = times[row['observation']['board']['mode']]
            if len(group['moe']) == 250:
                continue
            if index == 0:
                for a in ARMS:
                    for _ in range(10):
                        choose(a, row)
                    states[a].clear()
                    if a in workers:
                        workers[a].memory.clear()
            start = index % len(ARMS)
            actions = {}
            for a in ARMS[start:] + ARMS[:start]:
                before = time.thread_time_ns()
                actions[a] = choose(a, row)
                group[a].append((time.thread_time_ns() - before) / 1000)
                if not 0 <= actions[a] < len(row['actions']):
                    raise ValueError('illegal probe action')
            if actions['selective'] != actions['layered']:
                raise ValueError('probe control disagreed')
    report = {}
    for mode, measured in times.items():
        report[mode] = {}
        for a, values in measured.items():
            if len(values) != 250:
                raise ValueError('incomplete probe')
            report[mode][a] = dict(count=len(values), mean_us=sum(values) / len(values),
                                   p95_us=sorted(values)[(95 * len(values) - 1) // 100])
    board.write(output / 'timing.json', report)


def search_delta(reference, candidate):
    result = board.search.paired_improvement(reference, candidate)
    # Resample matched maps within families, preserving the balanced schedule.
    rng = random.Random(831)
    before, after = reference['neural'][0], candidate['neural'][0]
    families = [[(after[key]['discovered'] - r['discovered'], r['target_count'])
                 for key, r in before.items() if key[0] == family] for family in board.search.FAMILIES]
    draws = []
    for _ in range(4000):
        sample = [pair for rows in families for pair in rng.choices(rows, k=len(rows))]
        draws.append(sum(x for x, _ in sample) / sum(n for _, n in sample))
    draws.sort()
    result['aggregate']['paired_map_bootstrap95'] = [draws[99], draws[3899]]
    return result


def report(prior, output):
    prior_keys = ('weights_sha256', 'worker_sha256', 'trainer_sha256', 'probe_sha256')
    summary = {k: prior[k] for k in prior_keys}
    summary.update(match_seed=MATCH_SEED, search=SEARCH, modes={k: {} for k in board.MODES},
                   discovery_v2={}, classic_replays={})
    rows, maps = {}, {}
    get = board.search.read_json
    for arm in ARMS:
        scores = get(output / f'{arm}-matches.json')
        rows[arm] = scores['matches']
        schedule = board.bench.paired_schedule(scores)
        if (len(rows[arm]) != 2 * board.PAIRS or scores['seed'] != MATCH_SEED
                or not scores['evaluation']['strict_choices']
                or [e[2] for e in schedule] != list(board.MODES) * (board.PAIRS // 3)):
            raise ValueError('invalid board schedule')
        if arm == 'moe':
            reference = schedule
        if schedule != reference:
            raise ValueError('mismatched held-out board starts')
        replay = scores['classic_replay']
        if (replay['replay_divergences'] or replay['visibility_divergences']
                or replay['matches_checked'] != 2 * board.PAIRS // 3):
            raise ValueError('Classic replay or visibility failed')
        summary['classic_replays'][arm] = replay
        maps[arm] = board.search.validate_benchmark(get(output / f'{arm}-search.json'), **SEARCH)
        board.search.pair_runs(maps['moe'], maps[arm])
        v2 = board.search.summarize(maps[arm], 'neural')
        summary['discovery_v2'][arm] = v2
        if arm in ('local', 'selective', 'parallel'):
            receipts = get(output / f'{arm}-matches.activation.json')
            counts = get(output / f'{arm}-search.activation.json')['discovery']
            v2['activity'] = checked_activity(counts, v2['inference']['decisions'], arm)
        for stats in scores['by_mode']:
            mode = stats['mode']
            group = [r for r in rows[arm] if r['mode'] == mode]
            timing = next(t for t in scores['evaluation']['modes'] if t['mode'] == mode)
            record = dict(stats, games=len(group), timing=timing,
                          win_rate=stats['gnn_wins'] / len(group))
            if arm in ('local', 'selective', 'parallel'):
                record['activity'] = checked_activity(receipts[mode], timing['decisions'][0], arm)
            if mode != 'classic':
                field = 'control_scores' if mode == 'control' else 'objective_scores'
                record['mean_objective_margin'] = sum(
                    (r[field][0] - r[field][1]) * (1 if r['gnn_seat'] == 'P1' else -1)
                    for r in group) / len(group)
            summary['modes'][mode][arm] = record
    if rows['layered'] != rows['selective'] or maps['layered']['neural'][0] != maps['selective']['neural'][0]:
        raise ValueError('selective checkpoint no longer reproduces full greedy behavior')
    for mode in board.MODES:
        summary['modes'][mode]['parallel_win_delta'] = {
            arm: board.paired_delta(rows[arm], rows['parallel'], mode) for arm in ARMS[:-1]}
    summary['discovery_v2']['adaptive'] = board.search.summarize(maps['moe'], 'adaptive')
    summary['discovery_v2']['parallel_recall_delta'] = {
        arm: search_delta(maps[arm], maps['parallel']) for arm in ARMS[:-1]}
    summary['implementation_sha256'] = {
        p.name: board.pack.sha256(p) for p in (WORKER, WORKER.with_name('primitives.py'),
                                                board_select.WORKER, board.NEURAL / 'features.py')}
    summary['receipt_sha256'] = {p.name: board.pack.sha256(p) for p in sorted(output.glob('*.json'))
                                 if p.name != 'summary.json'}
    board.write(output / 'summary.json', summary)


def checked_activity(counts, total, arm):
    if arm == 'selective':
        return board_select.activations(counts, total)
    if counts['decisions'] != total or not total:
        raise ValueError('unaccounted decision')
    if arm == 'parallel':
        counts['mean_local_weight'] = counts['local_weight_sum'] / total
    return counts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ('trainer', 'source', 'output'):
        parser.add_argument(key, type=Path)
    parser.add_argument('arm', choices=(*ARMS, 'probe', 'report'))
    args = parser.parse_args()
    prior = board_select.verify(args.trainer, args.source)
    if args.arm == 'probe':
        probe(args.source, args.output)
    elif args.arm == 'report':
        report(prior, args.output)
    else:
        evaluate(args.trainer, args.source, args.output, args.arm)


if __name__ == '__main__':
    main()
