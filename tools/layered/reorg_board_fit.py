"""Fit switch benefits from the frozen teacher exports."""
from collections import Counter
from pathlib import Path
import sys

import numpy as np
import torch

import board
import board_select
from features import Frame, build_frame
from topology_board_worker import CHOICES, PENALTY, features, topology, train_selector


def inputs(current, previous):
    return np.concatenate((current, np.abs(current - previous)))


@torch.inference_mode()
def fit(trainer, source, prior, output):
    receipt = board_select.verify(trainer, source)
    board.runner.configure_torch()
    base = board.search.read_json(prior / 'fit.json')
    if base['weights_sha256'] != receipt['weights_sha256']['layered']:
        raise ValueError('selector uses different checkpoint')
    model = board_select.load(source / 'layered.pt', False)
    x, y, rows = [], [], {}
    for name in ('board', 'search'):
        path = prior / f'{name}.jsonl'
        expected = base['receipts'][name]
        if board.pack.sha256(path) != expected['sha256']:
            raise ValueError('changed training export')
        counts, states, previous = Counter(), {}, {}
        with path.open() as stream:
            for row in board.runner.decision_rows(stream):
                if name == 'search':
                    board.search.validate_observation(row, training=True)
                key = board.runner.unit_key(row)
                label = row.pop('teacher')
                frame = build_frame(row)
                variants = [topology(frame, k) for k in CHOICES]
                batch = Frame(*(torch.stack(v) for v in zip(*variants)))
                score, (gru, window) = model(batch, 1, states.get(key))
                states[key] = (gru[:, :1].repeat(1, 3, 1), window[:1].repeat(3, 1, 1))
                prev = previous.get(key)
                current = previous[key] = features(frame)
                counts['records'] += 1
                if len(row['actions']) == 1 or row.get('forced', False):
                    continue
                correct = score.argmax(1).numpy() == label
                if correct.any() and not correct.all():
                    counts['contrasts'] += 1
                    if prev is not None:
                        counts['used'] += 1
                        x.append(inputs(current, prev))
                        y.append(correct)
        if any(counts[k] != expected.get(k, 0) for k in ('records', 'contrasts')):
            raise ValueError('unreproduced training data')
        rows[name] = dict(counts)
    gate = train_selector(x, y)
    board.write(output / 'fit.json', dict(opening=base, switch=gate, training=rows,
                                          penalty=PENALTY, choices=CHOICES,
                                          prior_sha256=board.pack.sha256(prior / 'fit.json')))


if __name__ == '__main__':
    fit(*map(Path, sys.argv[1:]))
