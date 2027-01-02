"""Fresh demonstration panel for the frozen policies, independent of gameplay."""
from collections import Counter, defaultdict
from pathlib import Path
import subprocess
import sys

import board
import board_select
from reorg_board_worker import ARMS, Player

SEEDS = (473801, 473803)


def probe(trainer, source, output):
    board_select.verify(trainer, source)
    board.runner.configure_torch()
    fit = board.search.read_json(output / 'fit.json')
    if set(SEEDS).intersection(fit['opening']['train_seeds']):
        raise ValueError('probe duplicates training seed')
    results = defaultdict(Counter)
    receipts = {}
    for search, seed in enumerate(SEEDS):
        name = 'search' if search else 'board'
        path = output / f'{name}-probe.jsonl'
        games = 12 if search else 24
        if search:
            board.search.generate_training(trainer, path, games=games, seed=seed, budget=64)
        else:
            with path.open('w') as stream:
                subprocess.run([str(trainer), 'neural-training', '--mode-suite', 'all', '--games',
                                str(games), '--seed', str(seed)], stdout=stream, check=True, timeout=180)
        players = {arm: Player(board_select.load(
            source / ('moe.pt' if arm == 'moe' else 'layered.pt'), arm != 'moe'),
            arm, bool(search), fit) for arm in ARMS}
        seen = set()
        with path.open() as stream:
            for row in board.runner.decision_rows(stream):
                seen.add(row['game'])
                if search:
                    board.search.validate_observation(row, training=True)
                label = row.pop('teacher')
                if not 0 <= label < len(row['actions']):
                    raise ValueError('invalid teacher action')
                mode = 'discovery_v2' if search else row['observation']['board']['mode']
                picks = {k: player.pick(row)[0] for k, player in players.items()}
                if not row.get('forced', False) and len(row['actions']) > 1:
                    counts = results[mode]
                    counts['decisions'] += 1
                    for arm, action in picks.items():
                        counts[arm] += int(action == label)
                    for arm in ARMS[:-1]:
                        counts[f'different_from_{arm}'] += int(picks['sticky'] != picks[arm])
        if len(seen) != games:
            raise ValueError('incomplete probe')
        receipts[name] = dict(seed=seed, games=games, sha256=board.pack.sha256(path))
    board.write(output / 'teacher.json', dict(receipts=receipts, agreement=results))


if __name__ == '__main__':
    probe(*map(Path, sys.argv[1:]))
