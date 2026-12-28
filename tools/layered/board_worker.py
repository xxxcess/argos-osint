"""Greedy-only BBK conditional head. No retraining or skipped state transitions."""
import argparse
from collections import Counter, defaultdict
import os
from pathlib import Path
import sys

import numpy as np
import torch
from torch import nn

import board
from features import Frame, build_frame


class SelectiveHead(nn.Module):
    """Skip the residual experts if no convex router mixture can change argmax.

    For two inputs x and y the difference of expert scores is bounded by
    1.14² |W3| |W2| |W1 (x-y)|. Vertical bars are elementwise. SiLU's
    derivative has absolute value below 1.14 (1 + max((z-1) exp(-z)) for
    z >= 1). Expert bias terms cancel in this difference bound.
    """
    def __init__(self, head):
        super().__init__()
        self.full = head
        self.width = board.runner.WIDTH
        if head.shared is None or not head.experts:
            raise ValueError('hybrid MoE required')
        first = []
        gain = []
        for expert in head.experts:
            if (len(expert) != 5 or not all(isinstance(expert[i], nn.SiLU) for i in (1, 3))
                    or not all(isinstance(expert[i], nn.Linear) for i in (0, 2, 4))):
                raise ValueError('unexpected expert architecture')
            a, b, c = (expert[i].weight.detach().double().numpy() for i in (0, 2, 4))
            first.append(a)
            gain.append(1.14 ** 2 * (np.abs(c) @ np.abs(b))[0])
        self.first = np.vstack(first).T.copy()
        self.gain = np.stack(gain)
        self.route = None
        self.count = 0

    def safe(self, features, scores):
        best = int(scores.argmax())
        differences = features[best] - features
        projected = np.abs(differences @ self.first).reshape(len(scores), *self.gain.shape)
        bound = (projected * self.gain).sum(-1).max(-1)
        gaps = scores[best] - scores
        gaps[best] = np.inf
        # Additional numerical margin for float32 scoring and router summation.
        return bool(np.all(gaps > bound + 1e-3))

    def forward(self, decision, context):
        if decision.shape[0] != 1 or not 1 <= self.count <= decision.shape[1]:
            raise ValueError('expected one nonempty greedy decision')
        if self.count == 1:
            self.route = 'sole'
            return decision.new_zeros(decision.shape[:2])
        shared = self.full.shared(decision).squeeze(-1)
        x = decision[0, :self.count].detach().numpy().astype(np.float64)
        q = context[0, self.width:].detach().numpy()
        base = shared[0, :self.count].detach().numpy() + x[:, self.width:2*self.width] @ q / self.width**0.5
        if self.safe(x, base):
            self.route = 'bounded'
            return shared
        self.route = 'full'
        return self.full(decision, context)


def load(path, selective):
    model = board.runner.load_checkpoint(path, board.bench.VARIANT).eval()
    if selective:
        model.scorer = SelectiveHead(model.scorer).eval()
    return model


@torch.inference_mode()
def serve(checkpoint, report):
    model = load(checkpoint, True)
    activity = defaultdict(Counter)
    game = None
    memory = {}
    for row in board.runner.decision_rows(sys.stdin):
        if 'teacher' in row or 'critic_state' in row:
            raise ValueError('training fields in evaluation')
        current, unit = board.runner.unit_key(row)
        if game != current:
            game = current
            memory.clear()
        frame = Frame(*(v.unsqueeze(0) for v in build_frame(row)))
        model.scorer.count = len(row['actions'])
        logits, memory[unit] = model(frame, 1, memory.get(unit))
        selected = logits.argmax(1).item()
        if not frame.legal[0, selected]:
            raise ValueError('illegal selection')
        activity[row['observation']['board']['mode']][model.scorer.route] += 1
        print('{"selected": %d}' % selected, flush=True)
    board.write(report, activity)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command', choices=['serve'])
    parser.add_argument('--checkpoint', type=Path, required=True)
    parser.add_argument('--variant', choices=[board.bench.VARIANT], required=True)
    args = parser.parse_args()
    board.runner.configure_torch()
    serve(args.checkpoint, Path(os.environ['BOARD_ACTIVATION']))
