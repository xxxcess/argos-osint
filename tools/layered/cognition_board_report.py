"""Validate chronology, cost, paired samples and actual graph allocation."""
from collections import Counter, defaultdict
import gzip
import json
import math
from pathlib import Path
import sys

import numpy as np

import board
import board_select
import parallel_board
from cognition_board import MATCH_SEED, PAIRS, SEARCH
from cognition_board_worker import ARMS, CUES
from reorg_board_report import overall_delta


def replay(rows, arm, decisions, fit):
    if not rows or len(rows) != decisions:
        raise ValueError('incomplete decision history')
    traces = defaultdict(list)
    slots, example = {}, None
    choices = switches = full_count = full_choices = 0
    for _, game, unit, count, free, full, action, kind, cues, score, entropy, cpu in rows:
        if (not 0 <= action < count <= board.MAX_ACTIONS or cpu <= 0
                or (count == 1 and free)):
            raise ValueError('invalid event')
        key = game, unit
        before, n, memory = slots.get(key, (None, 0, None))
        expected = arm in ('moe', 'full')
        if arm == 'alternate':
            expected = free and n % 2 == 0
        if arm in ('observer', 'static'):
            gate = fit[arm]
            if (len(cues) != (6 if arm == 'observer' else 3)
                    or any(not 0 <= v <= 1.000001 for v in cues)
                    or cues[0] != (count - 1) / (board.MAX_ACTIONS - 1)):
                raise ValueError('invalid cue vector')
            value = gate['bias'] + sum(a * b for a, b in zip(cues, gate['weights'], strict=True))
            if not math.isclose(score, value, abs_tol=1e-10):
                raise ValueError('invalid gate score')
            expected = free and score >= gate['cutoff']
        if arm == 'observer':
            if not 0 <= entropy <= 1.000001 or (count == 1 and entropy):
                raise ValueError('invalid uncertainty')
            x, y = cues[:2]
            a, b, prior = memory or (x, y, 0.)
            if cues[3:] != [abs(x - a), abs(y - b), prior]:
                raise ValueError('observer chronology mismatch')
            memory = .75 * a + .25 * x, .75 * b + .25 * y, entropy
        if expected != full:
            raise ValueError('route mismatch')
        after = 'full' if full else 'local'
        if before is not None and after != before:
            switches += 1
            if example is None:
                example = key
        choices += int(free)
        full_count += int(full)
        full_choices += int(full and free)
        slots[key] = after, n + int(free), memory
        if arm == 'observer':
            traces[key].append(dict(step=len(traces[key]) + 1, game=game, unit=unit,
                                    free=free, legal_count=count, cues=dict(zip(CUES, cues)),
                                    score=score, cutoff=gate['cutoff'], before=before, after=after,
                                    action=action, kind=kind, entropy=entropy, cpu_us=cpu / 1000))
    times = np.array([r[-1] for r in rows]) / 1000
    p50, p95 = np.percentile(times, (50, 95))
    transitions = len(rows) - len(slots)
    stats = dict(decisions=decisions, choices=choices, full=full_count, full_choices=full_choices,
                 full_share=full_count / decisions, full_choice_share=full_choices / max(choices, 1),
                 transitions=transitions, switches=switches, switch_rate=switches / max(transitions, 1),
                 p50_cpu_us=float(p50), p95_cpu_us=float(p95), mean_cpu_us=float(times.mean()),
                 total_cpu_ms=float(times.sum() / 1000))
    return stats, traces[example or next(iter(traces))] if traces else []


def report(trainer, source, output):
    receipt = board_select.verify(trainer, source)
    get = board.search.read_json
    fit = get(output / 'fit.json')
    if fit['weights_sha256'] != receipt['weights_sha256']:
        raise ValueError('fit and engine weights differ')
    train_maps = {board.search.scenario_seed(fit['train_seeds'][1], i, held_out=False)
                  for i in range(fit['training']['search']['games'])}
    modes, totals = {k: {} for k in board.MODES}, {}
    rows, maps, v2, replays, examples = {}, {}, {}, {}, {}
    for arm in ARMS:
        match = get(output / f'{arm}-matches.json')
        schedule = board.bench.paired_schedule(match)
        rows[arm] = match['matches']
        if (len(rows[arm]) != PAIRS * 2 or match['seed'] != MATCH_SEED
                or not match['evaluation']['strict_choices']
                or len(set(s[1] for s in schedule)) != PAIRS
                or [s[2] for s in schedule] != list(board.MODES) * (PAIRS // 3)):
            raise ValueError('invalid schedule')
        if arm == 'moe':
            reference = schedule
        if schedule != reference:
            raise ValueError('unequal starts')
        check = replays[arm] = match['classic_replay']
        if (check['replay_divergences'] or check['visibility_divergences']
                or check['matches_checked'] != 2 * PAIRS // 3):
            raise ValueError('Classic replay failed')
        maps[arm] = board.search.validate_benchmark(get(output / f'{arm}-search.json'), **SEARCH)
        board.search.pair_runs(maps['moe'], maps[arm])
        if train_maps.intersection(seed for _, seed in maps[arm]['neural'][0]):
            raise ValueError('search data leakage')
        v2[arm] = board.search.summarize(maps[arm], 'neural')
        with gzip.open(output / f'{arm}-search.trace.json.gz') as stream:
            events = json.load(stream)
        if Counter(e[1] for e in events) != {
                r['game']: r['actions'] for r in maps[arm]['neural'][0].values()}:
            raise ValueError('search trace mismatch')
        v2[arm]['routing'], example = replay(events, arm, v2[arm]['inference']['decisions'], fit)
        if arm == 'observer':
            examples['discovery_v2'] = example
        with gzip.open(output / f'{arm}-matches.trace.json.gz') as stream:
            events = json.load(stream)
        if (set(e[1] for e in events) != set(range(PAIRS * 2))
                or any(rows[arm][e[1]]['mode'] != e[0] for e in events)):
            raise ValueError('match trace mismatch')
        for stats in match['by_mode']:
            mode = stats['mode']
            timing = next(t for t in match['evaluation']['modes'] if t['mode'] == mode)
            activity, example = replay([e for e in events if e[0] == mode], arm,
                                       timing['decisions'][0], fit)
            if arm == 'observer':
                examples[mode] = example
            modes[mode][arm] = dict(stats, timing=timing, routing=activity)
        totals[arm], _ = replay(events, arm, len(events), fit)
        for k in ('gnn_wins', 'planner_wins', 'draws', 'truncated'):
            totals[arm][k] = sum(g[arm][k] for g in modes.values())
    board.write(output / 'replay.json', examples)
    for mode in board.MODES:
        modes[mode]['observer_win_delta'] = {
            arm: board.paired_delta(rows[arm], rows['observer'], mode) for arm in ARMS[:-1]}
    for control in ('adaptive', 'serpentine', 'random'):
        v2[control] = board.search.summarize(maps['moe'], control)
    v2['observer_recall_delta'] = {
        arm: parallel_board.search_delta(maps[arm], maps['observer']) for arm in ARMS[:-1]}
    deltas = {arm: overall_delta(rows[arm], rows['observer']) for arm in ARMS[:-1]}
    teacher = get(output / 'teacher.json')
    probe = teacher['receipts']['search']
    probe_maps = {board.search.scenario_seed(probe['seed'], i, held_out=False)
                  for i in range(probe['games'])}
    if (set(probe_maps) & train_maps
            or probe_maps.intersection(seed for _, seed in maps['moe']['neural'][0])):
        raise ValueError('probe data leakage')
    summary = {k: receipt[k] for k in ('trainer_sha256', 'worker_sha256', 'weights_sha256')}
    summary.update(match_seed=MATCH_SEED, search=SEARCH, modes=modes, board_totals=totals,
                   discovery_v2=v2, observer_win_delta=deltas, classic_replays=replays,
                   fit=fit, teacher=teacher, bootstrap_repeats=4000)
    summary['receipts_sha256'] = {
        p.name: board.pack.sha256(p) for p in sorted(output.iterdir())
        if p.name != 'summary.json' and p.suffix in ('.json', '.gz')}
    summary['implementation_sha256'] = {
        p.name: board.pack.sha256(p) for p in sorted(Path(__file__).parent.glob('cognition_board*.py'))}
    board.write(output / 'summary.json', summary)


if __name__ == '__main__':
    report(*map(Path, sys.argv[1:]))
