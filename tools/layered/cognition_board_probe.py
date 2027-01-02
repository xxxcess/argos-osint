"""Shared demonstrations and a held-out check of observer allocation."""
from collections import Counter, defaultdict
from pathlib import Path
import subprocess
import sys

import torch

import board
import board_select
from cognition_board_worker import ARMS, Player
from features import Frame, build_frame

SEEDS = (234683, 613757)


@torch.inference_mode()
def check_choice(player, row, previous, event, label, counts):
    """Score one discarded path without changing the player's history."""
    frame = Frame(*(v.unsqueeze(0) for v in build_frame(row)))
    _, _, _, _, full, action, _, _, _, entropy = event
    model = player.local if full else player.full
    alternative, _ = model(frame, 1, previous)
    correct = action == label
    opposite = int(alternative.argmax()) == label
    counts['full_used'] += int(full)
    counts['entropy_match' if correct else 'entropy_miss'] += entropy
    counts['alternative_correct'] += int(opposite)
    if correct != opposite:
        counts['informative'] += 1
        counts['preferred_correct'] += int(correct)
        counts['full_better'] += int(full == correct)


def probe(trainer, source, output):
    board_select.verify(trainer, source)
    board.runner.configure_torch()
    fit = board.search.read_json(output / 'fit.json')
    if set(SEEDS).intersection(fit['train_seeds']):
        raise ValueError('duplicate seed')
    results, checks = defaultdict(Counter), defaultdict(Counter)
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
            source / ('moe.pt' if arm == 'moe' else 'layered.pt'), False),
            arm, bool(search), fit) for arm in ARMS}
        seen = set()
        with path.open() as stream:
            for row in board.runner.decision_rows(stream):
                game, unit = board.runner.unit_key(row)
                seen.add(game)
                if search:
                    board.search.validate_observation(row, training=True)
                label = row.pop('teacher')
                if not 0 <= label < len(row['actions']):
                    raise ValueError('invalid teacher action')
                mode = 'discovery_v2' if search else row['observation']['board']['mode']
                observer = players['observer']
                prior = observer.slots.get(unit) if observer.game == game else None
                picks = {k: player.pick(row) for k, player in players.items()}
                if not row.get('forced', False) and len(row['actions']) > 1:
                    counts = results[mode]
                    counts['decisions'] += 1
                    for arm, (action, _) in picks.items():
                        counts[arm] += int(action == label)
                    check_choice(observer, row, prior[0] if prior else None,
                                 picks['observer'][1], label, checks[mode])
        if len(seen) != games:
            raise ValueError('incomplete probe')
        receipts[name] = dict(seed=seed, games=games, sha256=board.pack.sha256(path))
    for mode, c in checks.items():
        observed = results[mode]['observer']
        for name, denom in [('match', observed), ('miss', results[mode]['decisions'] - observed)]:
            value = c.pop(f'entropy_{name}', 0)
            c[f'mean_entropy_{name}'] = value / denom if denom else None
        for key in ('informative', 'preferred_correct', 'full_better'):
            c.setdefault(key, 0)
    board.write(output / 'teacher.json', dict(receipts=receipts, agreement=results, observer=checks))


if __name__ == '__main__':
    probe(*map(Path, sys.argv[1:]))
