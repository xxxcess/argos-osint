"""Online compute selection from visible cues and lagged uncertainty."""
import argparse
import gzip
import json
import math
import os
from pathlib import Path
import sys
import time

import torch

import board
import board_select
from cognition_board_fit import CUES, observe, self_only, snapshot, uncertainty
from features import Frame, build_frame

ARMS = ('moe', 'full', 'local', 'alternate', 'static', 'observer')


def predict(gate, values):
    score = gate['bias'] + sum(a * b for a, b in zip(gate['weights'], values, strict=True))
    if not math.isfinite(score):
        raise ValueError('nonfinite allocation score')
    return score


class Player:
    def __init__(self, model, arm, search, fit):
        if arm not in ARMS or tuple(fit['cues']) != CUES:
            raise ValueError('invalid policy')
        self.arm, self.search = arm, search
        self.full = model
        self.local = self_only(model) if arm not in ('moe', 'full') else None
        self.gate = fit.get(arm)
        self.game, self.slots = None, {}

    @torch.inference_mode()
    def pick(self, row):
        if any(k in row for k in ('teacher', 'critic_state', 'hidden_targets', 'truth', 'target_cells')):
            raise ValueError('private evaluation input')
        if self.search:
            board.search.validate_observation(row)
        game, unit = board.runner.unit_key(row)
        if self.game != game:
            self.game = game
            self.slots.clear()
        state, previous, n = self.slots.get(unit, (None, None, 0))
        frame = build_frame(row)
        count = len(row['actions'])
        free = count > 1 and not row.get('forced', False)
        values = score = memory = entropy = None
        if self.arm == 'observer':
            values, mean = observe(frame, count, previous)
        elif self.arm == 'static':
            values = snapshot(frame, count)
        if self.arm in ('observer', 'static'):
            score = predict(self.gate, values)
            full = free and score >= self.gate['cutoff']
        elif self.arm == 'alternate':
            full = free and n % 2 == 0
        else:
            full = self.arm != 'local'
        batch = Frame(*(v.unsqueeze(0) for v in frame))
        model = self.full if full else self.local
        logits, state = model(batch, 1, state)
        action = int(logits.argmax())
        if not batch.legal[0, action] or not torch.isfinite(logits[batch.legal]).all():
            raise ValueError('invalid action')
        if self.arm == 'observer':
            entropy = uncertainty(logits[0], count)
            memory = (*mean, entropy)
        self.slots[unit] = state, memory, n + int(free)
        return action, [game, unit, count, free, full, action, row['actions'][action]['kind'],
                        values, score, entropy]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command', choices=['serve'])
    parser.add_argument('--variant', choices=[board.bench.VARIANT], required=True)
    parser.add_argument('--checkpoint', type=Path, required=True)
    args = parser.parse_args()
    board.runner.configure_torch()
    fit = board.search.read_json(Path(os.environ['COG_FIT']))
    arm = os.environ['COG_ARM']
    kind = 'moe' if arm == 'moe' else 'layered'
    if board.pack.sha256(args.checkpoint) != fit['weights_sha256'][kind]:
        raise ValueError('checkpoint mismatch')
    policy = Player(board_select.load(args.checkpoint, False), arm,
                    os.environ['COG_TASK'] == 'search', fit)
    trace = []
    for row in board.runner.decision_rows(sys.stdin):
        start = time.thread_time_ns()
        action, event = policy.pick(row)
        elapsed = time.thread_time_ns() - start
        trace.append([row['observation']['board']['mode'], *event, elapsed])
        print('{"selected": %d}' % action, flush=True)
    with gzip.open(os.environ['COG_TRACE'], 'wt') as stream:
        json.dump(trace, stream, separators=(',', ':'), allow_nan=False)


if __name__ == '__main__':
    main()
