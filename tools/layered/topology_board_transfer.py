"""Supplemental held-out-mode teacher agreement, independent of game test scores."""
import argparse
from pathlib import Path

import numpy as np
import torch

import board
import board_select
from features import Frame, build_frame
from topology_board_worker import CHOICES, features, topology, train_selector


@torch.inference_mode()
def observations(source, output):
    model = board_select.load(source / 'layered.pt', False)
    fit = board.search.read_json(output / 'fit.json')
    for filename in ('board', 'search'):
        path = output / f'{filename}.jsonl'
        if board.pack.sha256(path) != fit['receipts'][filename]['sha256']:
            raise ValueError('changed training data')
        states = {}
        with path.open() as stream:
            for row in board.runner.decision_rows(stream):
                if filename == 'search':
                    board.search.validate_observation(row, training=True)
                key = board.runner.unit_key(row)
                label = row.pop('teacher')
                frame = build_frame(row)
                variants = [topology(frame, k) for k in CHOICES]
                batch = Frame(*(torch.stack(values) for values in zip(*variants)))
                score, (gru, window) = model(batch, 1, states.get(key))
                states[key] = (gru[:, :1].repeat(1, 3, 1), window[:1].repeat(3, 1, 1))
                if len(row['actions']) > 1 and not row.get('forced', False):
                    mode = row['observation']['board']['mode'] if filename == 'board' else 'discovery_v2'
                    yield mode, features(frame), score.argmax(1).numpy() == label


def heldout(mode, modes, x, y):
    target = modes == mode
    contrasts = y.any(axis=1) & ~y.all(axis=1)
    learn = ~target & contrasts
    fit = train_selector(x[learn], y[learn])
    actions = np.argmax(x[target] @ fit['coef'] + fit['bias'], axis=1)
    choices = y[target]
    selected = choices[np.arange(len(choices)), actions]
    return dict(training_contrasts=int(learn.sum()), training_modes=sorted(set(modes[learn].tolist())),
                decisions=len(selected), contrasts=int((contrasts & target).sum()),
                teacher_matches={k: int(choices[:, i].sum()) for i, k in enumerate(CHOICES)}
                | {'learned': int(selected.sum())},
                chosen={name: int((actions == i).sum()) for i, name in enumerate(CHOICES)})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ('trainer', 'source', 'output'):
        parser.add_argument(key, type=Path)
    args = parser.parse_args()
    board_select.verify(args.trainer, args.source)
    board.runner.configure_torch()
    modes, x, y = (np.asarray(v) for v in zip(*observations(args.source, args.output)))
    result = {k: heldout(k, modes, x, y) for k in (*board.MODES, 'discovery_v2')}
    fit = board.search.read_json(args.output / 'fit.json')
    expected = sum(row.get('contrasts', 0) for row in fit['receipts'].values())
    if sum(r['contrasts'] for r in result.values()) != expected:
        raise ValueError('teacher choices did not reproduce')
    board.write(args.output / 'transfer.json', result)


if __name__ == '__main__':
    main()
