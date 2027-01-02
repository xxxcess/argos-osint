"""Learn a topology from training teachers and use only one active V4 inference path."""
import argparse
from collections import Counter, defaultdict
import os
from pathlib import Path
import subprocess
import sys

import numpy as np
import torch

import board
import board_select
from features import Frame, Relation, build_frame

CHOICES = ('full', 'pruned', 'local')
TRAIN_SEEDS = (421973, 421987)
PENALTY = 10.0


def topology(frame, name):
    rel = frame.relations
    if name == 'full':
        return frame
    if name == 'pruned':
        rel = rel.masked_fill((rel == Relation.NEARBY) | (rel == Relation.REMEMBERED), 0)
    elif name == 'local':
        rel = torch.zeros_like(rel)
    else:
        raise ValueError('unknown topology')
    return frame._replace(relations=rel)


def features(frame):
    """Use only public V4 tensors. Exclude identifiers, teacher and hidden state."""
    counts = np.bincount(frame.relations.numpy().ravel(), minlength=len(Relation))[1:]
    node = frame.nodes.numpy()
    # Values are typed by the same layout as features.Features.encode.
    return np.r_[np.log1p(counts), node[0, 5:8], node[0, 18:21],
                 node[1, -5:], frame.board.numpy()[:3].mean((1, 2))]


def train_selector(x, y):
    """Multi-output ridge with an unpenalized intercept and fixed penalty."""
    if not len(x):
        raise ValueError('no informative teacher disagreements')
    x, y = np.asarray(x), np.asarray(y, dtype=float)
    mean, scale = x.mean(0), np.maximum(.05, x.std(0))
    z = (x - mean) / scale
    w = np.linalg.solve(z.T @ z + PENALTY * np.eye(z.shape[1]), z.T @ (y - y.mean(0)))
    coef = w / scale[:, None]
    return dict(coef=coef.tolist(), bias=(y.mean(0) - mean @ coef).tolist())


@torch.inference_mode()
def training_rows(path, search, model, x, y):
    memory, games, counts = {}, set(), Counter()
    with path.open() as stream:
        for row in board.runner.decision_rows(stream):
            if search:
                board.search.validate_observation(row, training=True)
            key = board.runner.unit_key(row)
            games.add(key[0])
            teacher = row.pop('teacher')
            if not 0 <= teacher < len(row['actions']):
                raise ValueError('invalid teacher')
            frame = build_frame(row)
            variants = [topology(frame, k) for k in CHOICES]
            packed = Frame(*(torch.stack(values) for values in zip(*variants)))
            scores, (gru, tcn) = model(packed, 1, memory.get(key))
            # All three alternatives at the next step see the same teacher-forced
            # history of observations, encoded by the unmasked reference.
            memory[key] = (gru[:, :1].repeat(1, 3, 1), tcn[:1].repeat(3, 1, 1))
            counts['records'] += 1
            if row.get('forced', False) or len(row['actions']) == 1:
                continue
            correct = scores.argmax(1).numpy() == teacher
            if correct.any() and not correct.all():
                x.append(features(frame))
                y.append(correct)
                counts['contrasts'] += 1
                for k, win in zip(CHOICES, correct):
                    counts[k] += int(win)
    if len(games) != (32 if search else 48):
        raise ValueError('incomplete training export')
    return dict(counts, games=len(games), sha256=board.pack.sha256(path))


def fit(trainer, source, output):
    board.runner.configure_torch()
    model = board_select.load(source / 'layered.pt', False)
    x, y, receipts = [], [], {}
    for search, seed in enumerate(TRAIN_SEEDS):
        path = output / ('search.jsonl' if search else 'board.jsonl')
        if search:
            board.search.generate_training(trainer, path, games=32, seed=seed, budget=64)
        else:
            cmd = [str(trainer), 'neural-training', '--mode-suite', 'all',
                   '--games', '48', '--seed', str(seed)]
            with path.open('w') as stream:
                subprocess.run(cmd, stdout=stream, timeout=180, check=True)
        receipts[path.stem] = training_rows(path, search, model, x, y)
    result = train_selector(x, y)
    board.write(output / 'fit.json', dict(result, receipts=receipts, choices=CHOICES,
                                          train_seeds=TRAIN_SEEDS, penalty=PENALTY,
                                          weights_sha256=board.pack.sha256(source / 'layered.pt')))


class Policy:
    """One causal state per unit. Only the selected graph reaches the trunk."""

    def __init__(self, model, arm, search, selector=None):
        if arm not in ('learned', 'pruned', 'local'):
            raise ValueError('unsupported arm')
        self.model = model
        self.arm, self.search = arm, search
        self.memory, self.game = {}, None
        self.stats = defaultdict(Counter)
        if arm == 'learned':
            if tuple(selector['choices']) != CHOICES:
                raise ValueError('changed branch order')
            self.coef = np.asarray(selector['coef'])
            self.bias = np.asarray(selector['bias'])

    def choose(self, frame):
        if self.arm != 'learned':
            return self.arm
        estimate = features(frame) @ self.coef + self.bias
        if not np.isfinite(estimate).all():
            raise ValueError('invalid topology score')
        return CHOICES[int(estimate.argmax())]

    @torch.inference_mode()
    def pick(self, row):
        if any(k in row for k in ('teacher', 'critic_state', 'hidden_targets', 'truth', 'target_cells')):
            raise ValueError('private evaluation input')
        if self.search:
            board.search.validate_observation(row)
        current, unit = board.runner.unit_key(row)
        if current != self.game:
            self.game = current
            self.memory.clear()
        full = build_frame(row)
        branch = self.choose(full)
        frame = Frame(*(v.unsqueeze(0) for v in topology(full, branch)))
        self.model.scorer.count = len(row['actions'])
        logits, state = self.model(frame, 1, self.memory.get(unit))
        choice = int(logits.argmax())
        if not frame.legal[0, choice] or not torch.isfinite(logits[frame.legal]).all():
            raise ValueError('illegal or nonfinite decision')
        self.memory[unit] = state
        counts = self.stats[row['observation']['board']['mode']]
        counts[branch] += 1
        counts['decisions'] += 1
        counts['sole'] += int(self.model.scorer.count == 1)
        counts['expert_calls'] += int(self.model.scorer.route == 'full')
        return choice


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command', choices=['serve'])
    parser.add_argument('--variant', choices=[board.bench.VARIANT], required=True)
    parser.add_argument('--checkpoint', type=Path, required=True)
    args = parser.parse_args()
    board.runner.configure_torch()
    arm = os.environ['BOARD_PATH']
    selector = None
    if arm == 'learned':
        selector = board.search.read_json(Path(os.environ['BOARD_SELECTOR']))
        if selector['weights_sha256'] != board.pack.sha256(args.checkpoint):
            raise ValueError('selector checkpoint mismatch')
    policy = Policy(board_select.load(args.checkpoint, True), arm,
                    os.environ['BOARD_TASK'] == 'search', selector)
    for row in board.runner.decision_rows(sys.stdin):
        print('{"selected": %d}' % policy.pick(row), flush=True)
    board.write(Path(os.environ['BOARD_ACTIVATION']), policy.stats)


if __name__ == '__main__':
    main()
