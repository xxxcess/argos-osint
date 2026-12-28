"""Check paired schedules and replay topology transitions from decision traces."""
from collections import Counter, defaultdict
import gzip
import json
from pathlib import Path
import sys

import numpy as np

import board
import board_select
import parallel_board
from reorg_board import MATCH_SEED, PAIRS, REPLICA, SEARCH
from reorg_board_worker import ARMS, CHOICES, DWELL, MARGIN


def replay(rows, arm, decisions):
    """Independently verify graph transitions and gather one unit's trace."""
    if not rows or len(rows) != decisions:
        raise ValueError('incomplete decision history')
    traces, counts, links = defaultdict(list), Counter(), Counter()
    state, example = {}, None
    eligible = switches = rejected = 0
    for _, game, unit, free, proposal, gain, branch, action, cpu in rows:
        key = game, unit
        previous, age = state.get(key, (None, 0))
        if (not 0 <= branch < len(CHOICES) or not 0 <= proposal < len(CHOICES)
                or not 0 <= action < board.MAX_ACTIONS or not np.isfinite(gain)
                or gain < 0 or cpu <= 0 or free not in (0, 1)):
            raise ValueError('invalid event')
        if arm == 'moe' and (branch != 0 or proposal != 0):
            raise ValueError('MoE must use full graph')
        expected = proposal
        if previous is not None:
            if arm == 'opening':
                expected = previous
            elif arm == 'sticky':
                if free and age >= DWELL:
                    eligible += 1
                    if gain <= MARGIN:
                        rejected += int(proposal != previous)
                        expected = previous
                elif proposal != previous or gain:
                    raise ValueError('unexpected switch evaluation')
                if proposal == previous and gain:
                    raise ValueError('invalid advantage')
            if branch != previous:
                switches += 1
                links[f'{CHOICES[previous]} to {CHOICES[branch]}'] += 1
                if example is None:
                    example = key
        if branch != expected:
            raise ValueError('transition mismatch')
        counts[CHOICES[branch]] += 1
        state[key] = branch, age + 1 if branch == previous else 1
        traces[key].append(dict(step=len(traces[key]) + 1, game=game, unit=unit, free=bool(free),
                                proposal=CHOICES[proposal], gain=gain,
                                before=None if previous is None else CHOICES[previous],
                                after=CHOICES[branch], action=action, cpu_us=round(cpu / 1000, 3)))
    times = np.array([r[-1] for r in rows]) / 1000
    p50, p95 = np.percentile(times, (50, 95))
    stats = dict(decisions=decisions, histories=len(state), transitions=decisions - len(state),
                 switches=switches, switch_rate=switches / max(1, decisions - len(state)),
                 counts=counts, links=links, p50_cpu_us=float(p50),
                 p95_cpu_us=float(p95), total_cpu_ms=float(times.sum() / 1000))
    if arm == 'sticky':
        stats.update(gate_checks=eligible, rejected_by_margin=rejected)
    return stats, traces[example or next(iter(traces))]


def report(trainer, source, output):
    receipt = board_select.verify(trainer, source)
    get = board.search.read_json
    fit = get(output / 'fit.json')
    if fit['opening']['weights_sha256'] != receipt['weights_sha256']['layered']:
        raise ValueError('wrong tensors')
    teacher = get(output / 'teacher.json')
    train_maps = {board.search.scenario_seed(seed, i, held_out=False)
                  for seed, count in [(fit['opening']['train_seeds'][1],
                                       fit['opening']['receipts']['search']['games']),
                                      (teacher['receipts']['search']['seed'],
                                       teacher['receipts']['search']['games'])]
                  for i in range(count)}
    first = panel(output, MATCH_SEED, SEARCH, train_maps)
    second = panel(output / 'replica', *REPLICA, train_maps)
    summary = {k: receipt[k] for k in ('trainer_sha256', 'worker_sha256', 'weights_sha256')}
    summary.update(initial=first[0], replica=second[0], pooled=combine(first, second),
                   training=fit['training'], teacher=teacher, margin=MARGIN, min_dwell=DWELL,
                   bootstrap_repeats=4000)
    summary['receipts_sha256'] = {
        str(p.relative_to(output)): board.pack.sha256(p) for p in sorted(output.rglob('*'))
        if p.name != 'summary.json' and p.suffix in ('.json', '.gz')}
    summary['implementation_sha256'] = {
        p.name: board.pack.sha256(p) for p in sorted(Path(__file__).parent.glob('reorg_board*.py'))}
    board.write(output / 'summary.json', summary)


def panel(output, seed, search, train_maps):
    get = board.search.read_json
    events_by_mode = defaultdict(dict)
    modes = {k: {} for k in board.MODES}
    rows, maps, v2, replays, examples = {}, {}, {}, {}, {}
    for arm in ARMS:
        match = get(output / f'{arm}-matches.json')
        schedule = board.bench.paired_schedule(match)
        rows[arm] = match['matches']
        if (len(rows[arm]) != PAIRS * 2 or match['seed'] != seed
                or not match['evaluation']['strict_choices']
                or len(set(s[1] for s in schedule)) != PAIRS
                or [s[2] for s in schedule] != list(board.MODES) * (PAIRS // 3)):
            raise ValueError('invalid schedule')
        if arm == 'moe':
            reference = schedule
        if schedule != reference:
            raise ValueError('nonidentical starts')
        check = replays[arm] = match['classic_replay']
        if (check['replay_divergences'] or check['visibility_divergences']
                or check['matches_checked'] != 2 * PAIRS // 3):
            raise ValueError('Classic replay failed')
        maps[arm] = board.search.validate_benchmark(get(output / f'{arm}-search.json'), **search)
        board.search.pair_runs(maps['moe'], maps[arm])
        if train_maps.intersection(seed for _, seed in maps[arm]['neural'][0]):
            raise ValueError('search data leakage')
        v2[arm] = board.search.summarize(maps[arm], 'neural')
        with gzip.open(output / f'{arm}-search.trace.json.gz') as stream:
            events = json.load(stream)
        if Counter(e[1] for e in events) != {
                r['game']: r['actions'] for r in maps[arm]['neural'][0].values()}:
            raise ValueError('search trace mismatch')
        events_by_mode['discovery_v2'][arm] = events
        v2[arm]['routing'], example = replay(events, arm, v2[arm]['inference']['decisions'])
        if arm == 'sticky':
            examples['discovery_v2'] = example
        with gzip.open(output / f'{arm}-matches.trace.json.gz') as stream:
            events = json.load(stream)
        if (set(e[1] for e in events) != set(range(PAIRS * 2))
                or any(rows[arm][e[1]]['mode'] != e[0] for e in events)):
            raise ValueError('match trace mismatch')
        for stats in match['by_mode']:
            mode = stats['mode']
            timing = next(t for t in match['evaluation']['modes'] if t['mode'] == mode)
            events_by_mode[mode][arm] = [e for e in events if e[0] == mode]
            activity, example = replay(events_by_mode[mode][arm], arm,
                                       timing['decisions'][0])
            if arm == 'sticky':
                examples[mode] = example
            modes[mode][arm] = dict(stats, timing=timing, routing=activity)

    board.write(output / 'replay.json', examples)
    result = metrics(modes, v2, rows, maps)
    result.update(match_seed=seed, search=search, classic_replays=replays)
    return result, rows, maps, events_by_mode


def combine(first, second):
    a, left, old_maps, old_events = first
    b, right, new_maps, new_events = second
    if {r['start_sha256'] for r in left['moe']} & {r['start_sha256'] for r in right['moe']}:
        raise ValueError('replicated start')
    modes = {k: {} for k in board.MODES}
    rows, maps, v2 = {}, {}, {}
    for arm in ARMS:
        rows[arm] = left[arm] + right[arm]
        maps[arm] = {}
        for name in old_maps[arm]:
            before, after = old_maps[arm][name][0], new_maps[arm][name][0]
            if before.keys() & after.keys():
                raise ValueError('replicated map')
            maps[arm][name] = (before | after, None)
        v2[arm] = board.search.summarize(maps[arm], 'neural')
        for mode in (*board.MODES, 'discovery_v2'):
            events = old_events[mode][arm] + [
                [r[0], r[1] + 2 * PAIRS, *r[2:]] for r in new_events[mode][arm]]
            routing, _ = replay(events, arm, len(events))
            if mode == 'discovery_v2':
                v2[arm]['routing'] = routing
            else:
                stats = {k: a['modes'][mode][arm][k] + b['modes'][mode][arm][k]
                         for k in ('gnn_wins', 'draws', 'planner_wins', 'truncated')}
                modes[mode][arm] = dict(stats, routing=routing)
    return metrics(modes, v2, rows, maps)


def overall_delta(first, second):
    # The schedule cycles through modes, two seats per start. Keep mode weights fixed.
    def wins(r):
        return int(r['result'] == 'gnn_win')
    shifts = np.array([wins(b) - wins(a) for a, b in zip(first, second)])
    pairs = shifts.reshape(-1, len(board.MODES), 2).mean(axis=2)
    rng = np.random.default_rng(732)
    draws = sum(rng.choice(col, size=(4000, len(col))).mean(axis=1) for col in pairs.T)
    interval = np.sort(draws / len(board.MODES))[[99, 3899]]
    return dict(delta=float(pairs.mean()), paired_start_bootstrap95=interval.tolist())


def metrics(modes, v2, rows, maps):
    for mode in board.MODES:
        modes[mode]['sticky_win_delta'] = {
            arm: board.paired_delta(rows[arm], rows['sticky'], mode) for arm in ARMS[:-1]}
    for control in ('adaptive', 'serpentine', 'random'):
        v2[control] = board.search.summarize(maps['moe'], control)
    v2['sticky_recall_delta'] = {
        arm: parallel_board.search_delta(maps[arm], maps['sticky']) for arm in ARMS[:-1]}
    totals = {}
    for arm in ARMS:
        by_mode = [m[arm] for m in modes.values()]
        totals[arm] = {key: sum(row[key] for row in by_mode)
                       for key in ('gnn_wins', 'draws', 'planner_wins')}
        totals[arm].update({key: sum(row['routing'][key] for row in by_mode)
                            for key in ('decisions', 'transitions', 'switches', 'total_cpu_ms')})
        total = totals[arm]
        total['switch_rate'] = total['switches'] / total['transitions']
        total['mean_cpu_us'] = total['total_cpu_ms'] * 1000 / total['decisions']
    deltas = {arm: overall_delta(rows[arm], rows['sticky']) for arm in ARMS[:-1]}
    return dict(modes=modes, discovery_v2=v2, board_totals=totals, sticky_win_delta=deltas)


if __name__ == '__main__':
    report(*map(Path, sys.argv[1:]))
