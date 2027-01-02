"""Paired offline BBK conditional execution, see board.md."""
import argparse
from collections import Counter
import os
from pathlib import Path
import subprocess
import sys
import time

import torch

import board
from board_worker import load
from features import Frame, build_frame

ARMS = (*board.ARMS, 'selective')
SETS = {
    'repeat': (board.MATCH_SEED, board.SEARCH['seed']),
    'fresh': (743018, 185452),
}
WORKER = Path(__file__).resolve().with_name('board_worker.py')


def verify(trainer, source):
    summary = board.search.read_json(source / 'summary.json')
    if board.pack.sha256(trainer) != summary['trainer_sha256']:
        raise ValueError('trainer changed')
    if board.pack.sha256(board.NEURAL / 'runner.py') != summary['worker_sha256']:
        raise ValueError('worker changed')
    for arm in board.ARMS:
        if board.pack.sha256(source / f'{arm}.pt') != summary['weights_sha256'][arm]:
            raise ValueError(f'{arm} checkpoint changed')
    if board.pack.sha256(source / 'probe.jsonl') != summary['probe_sha256']:
        raise ValueError('probe changed')
    return summary


def evaluate(trainer, source, output, name):
    selective = name == 'selective'
    worker = WORKER if selective else board.NEURAL / 'runner.py'
    checkpoint = source / ('layered.pt' if selective else f'{name}.pt')
    for suite, (seed, search_seed) in SETS.items():
        root = output / suite
        root.mkdir(parents=True, exist_ok=True)
        for mode, args in (
            ('matches', ['benchmark-neural', '--pairs', str(board.PAIRS), '--seed', str(seed),
                         '--mode-suite', 'all']),
            ('search', ['discovery-v2-benchmark', '--games', str(board.SEARCH['games']),
                        '--seed', str(search_seed), '--budget', str(board.SEARCH['budget'])])
        ):
            command = [str(trainer), *args, '--variant', board.bench.VARIANT,
                       '--python', sys.executable, '--worker', str(worker),
                       '--checkpoint', str(checkpoint)]
            path = root / f'{name}-{mode}.json'
            env = None
            if selective:
                env = dict(os.environ, BOARD_ACTIVATION=str(path.with_suffix('.activation.json')))
            with path.open('w') as stream:
                subprocess.run(command, stdout=stream, env=env, check=True, timeout=300)


def activations(counts, total):
    if total != sum(counts.values()) or total <= 0:
        raise ValueError('missing board activation receipts')
    return {key: counts.get(key, 0) for key in ('full', 'bounded', 'sole')} | {
        'decisions': total, 'expert_activation': counts.get('full', 0) / total}


@torch.inference_mode()
def probe(source, output):
    """Rotate model order and preserve history even on single-action observations."""
    models = {name: load(source / ('layered.pt' if name == 'selective' else f'{name}.pt'),
                         name == 'selective') for name in ARMS}
    memory = {name: {} for name in ARMS}
    cpu = {mode: {name: [] for name in ARMS} for mode in board.MODES}
    counts = {mode: Counter() for mode in board.MODES}
    with (source / 'probe.jsonl').open() as stream:
        for i, row in enumerate(board.runner.decision_rows(stream)):
            teacher = row.pop('teacher')
            mode = row['observation']['board']['mode']
            key = board.runner.unit_key(row)
            frame = Frame(*(v.unsqueeze(0) for v in build_frame(row)))
            size = len(row['actions'])
            models['selective'].scorer.count = size
            if i == 0:
                for model in models.values():
                    for _ in range(16):
                        model(frame, 1)
            choices = {}
            start = i % len(ARMS)
            for arm in ARMS[start:] + ARMS[:start]:
                model = models[arm]
                state = memory[arm].get(key)
                before = time.thread_time_ns()
                logits, memory[arm][key] = model(frame, 1, state)
                selected = int(logits.argmax())
                elapsed = time.thread_time_ns() - before
                if not frame.legal[0, selected]:
                    raise ValueError('illegal choice')
                choices[arm] = selected
                cpu[mode][arm].append(elapsed / 1000)
                if size > 1 and not row.get('forced', False):
                    counts[mode][arm] += int(selected == teacher)
            if size > 1 and not row.get('forced', False):
                counts[mode]['choices'] += 1
            counts[mode][models['selective'].scorer.route] += 1
            if choices['layered'] != choices['selective']:
                raise ValueError('conditional exit changed planner-probe choice')
            if not all(torch.equal(a, b) for a, b in zip(memory['layered'][key], memory['selective'][key])):
                raise ValueError('conditional exit changed causal history')
    report = {}
    for mode, timings in cpu.items():
        score = counts[mode]
        report[mode] = {}
        for arm, samples in timings.items():
            samples.sort()
            n = len(samples)
            report[mode][arm] = {
                'decisions': n,
                'mean_us': sum(samples) / n,
                'p50_us': samples[(n * 50 - 1) // 100],
                'p95_us': samples[(n * 95 - 1) // 100],
                'choices': score['choices'],
                'teacher_agreement': score[arm] / score['choices']}
        report[mode]['activation'] = activations({k: score[k] for k in ('full', 'bounded', 'sole')}, n)
    board.write(output / 'probe.json', report)


def suite_report(source, root, suite, seed, search_seed):
    get = board.search.read_json
    games, maps = {}, {}
    result = {'match_seed': seed, 'search_seed': search_seed,
              'modes': {m: {} for m in board.MODES}, 'discovery_v2': {}}
    for arm in ARMS:
        scores = get(root / f'{arm}-matches.json')
        games[arm] = scores['matches']
        schedule = board.bench.paired_schedule(scores)
        if (len(schedule) != board.PAIRS or len(games[arm]) != 2 * board.PAIRS
                or scores['seed'] != seed or not scores['evaluation']['strict_choices']
                or [entry[2] for entry in schedule] != list(board.MODES) * (board.PAIRS // 3)):
            raise ValueError('invalid BBK pairing')
        if arm == 'moe':
            reference = schedule
        elif schedule != reference:
            raise ValueError('unequal starting positions')
        config = board.SEARCH | {'seed': search_seed}
        maps[arm] = board.search.validate_benchmark(get(root / f'{arm}-search.json'), **config)
        board.search.pair_runs(maps['moe'], maps[arm])
        if suite == 'repeat' and arm in board.ARMS:
            if (get(source / f'{arm}-matches.json')['matches'] != games[arm]
                    or board.search.validate_benchmark(
                        get(source / f'{arm}-search.json'), **config)['neural'][0] != maps[arm]['neural'][0]):
                raise ValueError('frozen control did not reproduce')
        for stats in scores['by_mode']:
            mode = stats['mode']
            timing = next(m for m in scores['evaluation']['modes'] if m['mode'] == mode)
            rows = [r for r in games[arm] if r['mode'] == mode]
            summary = {**stats, 'games': len(rows), 'win_rate': stats['gnn_wins'] / len(rows),
                       'timing': timing}
            if mode != 'classic':
                field = 'objective_scores' if mode == 'discovery' else 'control_scores'
                summary['mean_objective_margin'] = sum(
                    (r[field][0] - r[field][1]) * (1 if r['gnn_seat'] == 'P1' else -1)
                    for r in rows) / len(rows)
            result['modes'][mode][arm] = summary
        result['discovery_v2'][arm] = board.search.summarize(maps[arm], 'neural')
    result['discovery_v2']['adaptive'] = board.search.summarize(maps['moe'], 'adaptive')
    if (games['selective'] != games['layered'] or
            maps['selective']['neural'][0] != maps['layered']['neural'][0]):
        raise ValueError('selective exit changed match or search receipts')
    counts = get(root / 'selective-matches.activation.json')
    for mode, stats in result['modes'].items():
        stats['activation'] = activations(counts[mode], stats['selective']['timing']['decisions'][0])
        stats['selective_win_delta'] = {
            arm: board.paired_delta(games[arm], games['selective'], mode) for arm in board.ARMS}
    result['discovery_v2']['activation'] = activations(
        get(root / 'selective-search.activation.json')['discovery'],
        maps['selective']['neural'][1]['decisions'])
    result['sha256'] = {p.name: board.pack.sha256(p) for p in root.glob('*.json')}
    return result


def report(source, output):
    old = board.search.read_json(source / 'summary.json')
    summary = {key: old[key] for key in ('weights_sha256', 'worker_sha256', 'trainer_sha256', 'probe_sha256')}
    summary['selective_worker_sha256'] = board.pack.sha256(WORKER)
    summary['probe'] = board.search.read_json(output / 'probe.json')
    for suite, (seed, search_seed) in SETS.items():
        summary[suite] = suite_report(source, output / suite, suite, seed, search_seed)
    board.write(output / 'summary.json', summary)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('trainer', type=Path)
    parser.add_argument('source', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('stage', choices=[*ARMS, 'probe', 'report'])
    args = parser.parse_args()
    board.runner.configure_torch()
    verify(args.trainer, args.source)
    if args.stage in ARMS:
        evaluate(args.trainer, args.source, args.output, args.stage)
    elif args.stage == 'probe':
        probe(args.source, args.output)
    else:
        report(args.source, args.output)


if __name__ == '__main__':
    main()
