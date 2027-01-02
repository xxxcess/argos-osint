"""One active graph, with a per-unit topology lifetime and causal switch test."""
import argparse
import gzip
import json
import os
from pathlib import Path
import sys
import time

import numpy as np
import torch

import board
import board_select
from features import Frame, build_frame
from reorg_board_fit import inputs
from topology_board_worker import CHOICES, features, topology

ARMS = ('moe', 'repeated', 'opening', 'sticky')
DWELL = 3
MARGIN = .10


def score(gate, x):
    result = x @ gate[0] + gate[1]
    if not np.isfinite(result).all():
        raise ValueError('nonfinite gate scores')
    return result


def transition(arm, prior, age, free, proposed, advantage):
    if prior is None or arm == 'repeated':
        return proposed
    if arm == 'sticky' and free and age >= DWELL and advantage > MARGIN:
        return proposed
    return prior


class Player:
    def __init__(self, model, arm, search, fit):
        if arm not in ARMS or tuple(fit['choices']) != CHOICES:
            raise ValueError('invalid policy')
        self.model, self.arm, self.search = model, arm, search
        self.gates = {k: (np.asarray(fit[k]['coef']), np.asarray(fit[k]['bias']))
                      for k in ('opening', 'switch')}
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
        prior, age, previous, state = self.slots.get(unit, (None, 0, None, None))
        frame = build_frame(row)
        free = len(row['actions']) > 1 and not row.get('forced', False)
        current, gain, proposal = None, 0., prior
        if self.arm == 'moe':
            proposal = 0
        elif prior is None or self.arm == 'repeated':
            current = features(frame)
            proposal = int(score(self.gates['opening'], current).argmax())
        elif self.arm == 'sticky':
            current = features(frame)
            if free and age >= DWELL:
                estimates = score(self.gates['switch'], inputs(current, previous))
                proposal = int(estimates.argmax())
                gain = float(estimates[proposal] - estimates[prior])
        branch = transition(self.arm, prior, age, free, proposal, gain)
        batch = Frame(*(v.unsqueeze(0) for v in topology(frame, CHOICES[branch])))
        if self.arm != 'moe':
            self.model.scorer.count = len(row['actions'])
        logits, state = self.model(batch, 1, state)
        action = int(logits.argmax())
        if not batch.legal[0, action] or not torch.isfinite(logits[batch.legal]).all():
            raise ValueError('invalid action')
        self.slots[unit] = (branch, age + 1 if branch == prior else 1, current, state)
        return action, [game, unit, int(free), proposal, gain, branch, action]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('command', choices=['serve'])
    p.add_argument('--variant', choices=[board.bench.VARIANT], required=True)
    p.add_argument('--checkpoint', type=Path, required=True)
    args = p.parse_args()
    board.runner.configure_torch()
    fit = board.search.read_json(Path(os.environ['REORG_FIT']))
    arm = os.environ['REORG_ARM']
    if arm != 'moe' and board.pack.sha256(args.checkpoint) != fit['opening']['weights_sha256']:
        raise ValueError('checkpoint mismatch')
    policy = Player(board_select.load(args.checkpoint, arm != 'moe'), arm,
                    os.environ['REORG_TASK'] == 'search', fit)
    trace = []
    for row in board.runner.decision_rows(sys.stdin):
        start = time.thread_time_ns()
        action, event = policy.pick(row)
        elapsed = time.thread_time_ns() - start
        trace.append([row['observation']['board']['mode'], *event, elapsed])
        print('{"selected": %d}' % action, flush=True)
    with gzip.open(os.environ['REORG_TRACE'], 'wt') as f:
        json.dump(trace, f, separators=(',', ':'), allow_nan=False)


if __name__ == '__main__':
    main()
