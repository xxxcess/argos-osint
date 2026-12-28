"""Offline greedy BBK worker with isolated local and typed-graph recurrent paths."""
import argparse
from collections import Counter, defaultdict
import os
from pathlib import Path
import sys

import torch

import board
from features import Frame, build_frame


def views(row, dual, search):
    """Mask only typed edges. Both paths use the same engine-visible perception."""
    if any(k in row for k in ('teacher', 'critic_state', 'hidden_targets', 'truth', 'target_cells')):
        raise ValueError('private fields on the inference path')
    if search:
        board.search.validate_observation(row)
    full = build_frame(row)
    local = full._replace(relations=torch.zeros_like(full.relations))
    if dual:
        return Frame(*(torch.stack(pair) for pair in zip(local, full)))
    return Frame(*(v.unsqueeze(0) for v in local))


class Policy:
    """Batch rows retain distinct GRU and TCN tracks per game and observing unit."""

    def __init__(self, model, arm, search):
        if arm not in ('local', 'parallel'):
            raise ValueError('expected local or parallel')
        self.model = model
        self.dual = arm == 'parallel'
        if self.dual:
            from primitives import combine
            self.combine = combine
        self.search = search
        self.game = None
        self.memory = {}
        self.stats = defaultdict(Counter)

    @torch.inference_mode()
    def pick(self, row):
        frame = views(row, self.dual, self.search)
        current, unit = board.runner.unit_key(row)
        if current != self.game:
            self.memory.clear()
            self.game = current
        logits, state = self.model(frame, 1, self.memory.get(unit))
        if not torch.isfinite(logits[frame.legal]).all():
            raise ValueError('non-finite legal logits')
        st = self.stats[row['observation']['board']['mode']]
        selected = int(logits[0].argmax())
        if self.dual:
            fusion = self.combine(logits[:1].numpy(), logits[1:].numpy(), frame.legal[:1].numpy())
            selected = int(fusion.scores[0].argmax())
            st['local_weight_sum'] += float(fusion.local_weight[0])
            st['disagreements'] += int(logits[0].argmax() != logits[1].argmax())
            st['changed_from_graph'] += int(selected != logits[1].argmax())
        if not frame.legal[0, selected]:
            raise ValueError('illegal action')
        st['decisions'] += 1
        st['sole'] += int(len(row['actions']) == 1)
        self.memory[unit] = state
        return selected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command', choices=['serve'])
    parser.add_argument('--variant', choices=[board.bench.VARIANT], required=True)
    parser.add_argument('--checkpoint', type=Path, required=True)
    args = parser.parse_args()
    board.runner.configure_torch()
    policy = Policy(board.runner.load_checkpoint(args.checkpoint, args.variant).eval(),
                    os.environ['BOARD_PATH'], os.environ['BOARD_TASK'] == 'search')
    for row in board.runner.decision_rows(sys.stdin):
        print('{"selected": %d}' % policy.pick(row), flush=True)
    board.write(Path(os.environ['BOARD_ACTIVATION']), policy.stats)


if __name__ == '__main__':
    main()
