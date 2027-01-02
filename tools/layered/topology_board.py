"""Fresh board and hidden-target schedule for offline topology selection."""
import argparse
import os
from pathlib import Path
import subprocess
import sys

import board
import board_select
import parallel_board

MATCH_SEED = 938227
SEARCH = dict(board.SEARCH, seed=393241)
ARMS = ('moe', 'selective', 'parallel', 'local', 'pruned', 'learned')
WORKER = Path(__file__).with_name('topology_board_worker.py').resolve()


def evaluate(trainer, source, output, arm):
    worker = {
        'moe': board.NEURAL / 'runner.py',
        'selective': board_select.WORKER,
        'parallel': parallel_board.WORKER,
    }.get(arm, WORKER)
    checkpoint = source / ('moe.pt' if arm == 'moe' else 'layered.pt')
    for task, args in (
        ('matches', ['benchmark-neural', '--pairs', str(board.PAIRS), '--seed', str(MATCH_SEED),
                     '--mode-suite', 'all']),
        ('search', ['discovery-v2-benchmark', '--games', str(SEARCH['games']),
                    '--seed', str(SEARCH['seed']), '--budget', str(SEARCH['budget'])]),
    ):
        path = output / f'{arm}-{task}.json'
        env = dict(os.environ, BOARD_ACTIVATION=str(path.with_suffix('.activation.json')),
                   BOARD_PATH=arm, BOARD_TASK=task, BOARD_SELECTOR=str(output / 'fit.json'))
        cmd = [str(trainer), *args, '--variant', board.bench.VARIANT, '--python', sys.executable,
               '--worker', str(worker), '--checkpoint', str(checkpoint)]
        with path.open('w') as stream:
            subprocess.run(cmd, stdout=stream, check=True, timeout=600, env=env)


def activity(raw, total, arm):
    if arm in ('selective', 'parallel'):
        return parallel_board.checked_activity(raw, total, arm)
    counts = {name: raw.get(name, 0) for name in ('full', 'pruned', 'local')}
    if not total or sum(counts.values()) != total or raw['decisions'] != total:
        raise ValueError('missing topology decisions')
    if arm in counts and counts[arm] != total:
        raise ValueError('unexpected branch on fixed topology')
    return raw | counts


def report(receipt, output):
    get = board.search.read_json
    rows, maps = {}, {}
    summary = {k: receipt[k] for k in ('trainer_sha256', 'worker_sha256', 'weights_sha256')}
    fit = get(output / 'fit.json')
    if fit['weights_sha256'] != receipt['weights_sha256']['layered']:
        raise ValueError('fit and test tensors differ')
    train_keys = {board.search.scenario_seed(fit['train_seeds'][1], i, held_out=False)
                  for i in range(fit['receipts']['search']['games'])}
    summary.update(match_seed=MATCH_SEED, search=SEARCH, modes={m: {} for m in board.MODES},
                   discovery_v2={}, classic_replays={}, training=fit['receipts'],
                   selector_transfer=get(output / 'transfer.json'))
    for arm in ARMS:
        match = get(output / f'{arm}-matches.json')
        rows[arm] = match['matches']
        schedule = board.bench.paired_schedule(match)
        if (len(rows[arm]) != board.PAIRS * 2 or match['seed'] != MATCH_SEED
                or not match['evaluation']['strict_choices']
                or [s[2] for s in schedule] != list(board.MODES) * (board.PAIRS // 3)):
            raise ValueError('invalid schedule')
        if arm == 'moe':
            reference = schedule
        if schedule != reference:
            raise ValueError('unequal paired starts')
        replay = match['classic_replay']
        if (replay['replay_divergences'] or replay['visibility_divergences']
                or replay['matches_checked'] != 2 * board.PAIRS // 3):
            raise ValueError('Classic replay failed')
        summary['classic_replays'][arm] = replay
        maps[arm] = board.search.validate_benchmark(get(output / f'{arm}-search.json'), **SEARCH)
        if train_keys.intersection(seed for _, seed in maps[arm]['neural'][0]):
            raise ValueError('overlap with training maps')
        board.search.pair_runs(maps['moe'], maps[arm])
        v2 = board.search.summarize(maps[arm], 'neural')
        summary['discovery_v2'][arm] = v2
        if arm != 'moe':
            counts = get(output / f'{arm}-matches.activation.json')
            search = get(output / f'{arm}-search.activation.json')['discovery']
            v2['activity'] = activity(search, v2['inference']['decisions'], arm)
        for stats in match['by_mode']:
            mode = stats['mode']
            group = [r for r in rows[arm] if r['mode'] == mode]
            timing = next(t for t in match['evaluation']['modes'] if t['mode'] == mode)
            record = dict(stats, games=len(group), timing=timing,
                          win_rate=stats['gnn_wins'] / len(group))
            if arm != 'moe':
                record['activity'] = activity(counts[mode], timing['decisions'][0], arm)
            if mode != 'classic':
                field = 'control_scores' if mode == 'control' else 'objective_scores'
                record['mean_objective_margin'] = sum(
                    (r[field][0] - r[field][1]) * (1 if r['gnn_seat'] == 'P1' else -1)
                    for r in group) / len(group)
            summary['modes'][mode][arm] = record
    for mode in board.MODES:
        summary['modes'][mode]['learned_win_delta'] = {
            arm: board.paired_delta(rows[arm], rows['learned'], mode) for arm in ARMS[:-1]}
    summary['discovery_v2']['adaptive'] = board.search.summarize(maps['moe'], 'adaptive')
    summary['discovery_v2']['learned_recall_delta'] = {
        arm: parallel_board.search_delta(maps[arm], maps['learned']) for arm in ARMS[:-1]}
    summary['implementation_sha256'] = {
        p.name: board.pack.sha256(p) for p in (WORKER, Path(__file__), parallel_board.WORKER,
                                               WORKER.with_name('topology_board_transfer.py'),
                                               WORKER.with_name('primitives.py'), board_select.WORKER,
                                               board.NEURAL / 'features.py')}
    summary['receipt_sha256'] = {p.name: board.pack.sha256(p) for p in sorted(output.glob('*.json'))
                                 if p.name != 'summary.json'}
    board.write(output / 'summary.json', summary)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('trainer', 'source', 'output'):
        parser.add_argument(name, type=Path)
    parser.add_argument('stage', choices=(*ARMS, 'fit', 'report'))
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    receipt = board_select.verify(args.trainer, args.source)
    if args.stage == 'fit':
        from topology_board_worker import fit
        fit(args.trainer, args.source, args.output)
    elif args.stage == 'report':
        report(receipt, args.output)
    else:
        evaluate(args.trainer, args.source, args.output, args.stage)


if __name__ == '__main__':
    main()
