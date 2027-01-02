"""Learn compact graph-compute allocation from frozen training observations."""
from collections import Counter
import copy
import math
from pathlib import Path
import sys

import numpy as np
import torch
from torch import nn
from torch.nn import functional as F

import board
import board_select
from features import Frame, Relation, build_frame
from topology_board_worker import PENALTY, train_selector

CUES = ('choice_load', 'contact_load', 'known_fraction',
        'choice_surprise', 'contact_surprise', 'prior_entropy')


class SelfOnly(nn.Module):
    """Evaluate graph blocks at zero incoming messages, skipping neighbor products."""

    def __init__(self, layer):
        super().__init__()
        w = layer.combine.weight
        self.register_buffer('weight', w[:, :w.shape[0]].detach().contiguous())
        self.register_buffer('bias', layer.combine.bias.detach())
        self.normalize = layer.normalize

    def forward(self, nodes, adjacency):
        return self.normalize(nodes + F.silu(F.linear(nodes, self.weight, self.bias)))


def self_only(model):
    local = copy.deepcopy(model)
    local.graph = nn.ModuleList(SelfOnly(layer) for layer in local.graph)
    # No relation planes need constructing in the original Policy.forward.
    local.edge_types = local.edge_types[:0]
    return local.eval()


def snapshot(frame, count):
    edges = frame.relations.numpy()
    contacts = int(np.count_nonzero(edges >= Relation.NEARBY)
                   + np.count_nonzero(edges == Relation.REMEMBERED)
                   + np.count_nonzero(edges == Relation.OBSERVED))
    return (count - 1) / (board.MAX_ACTIONS - 1), contacts / (contacts + 10), \
        float(frame.board[1].numpy().mean())


def observe(frame, count, prior):
    choices, contacts, known = snapshot(frame, count)
    expected_choices, expected_contacts, entropy = prior or (choices, contacts, 0.)
    x = (choices, contacts, known, abs(choices - expected_choices),
         abs(contacts - expected_contacts), entropy)
    next_mean = (.75 * expected_choices + .25 * choices, .75 * expected_contacts + .25 * contacts)
    return x, next_mean


def uncertainty(logits, count):
    if count == 1:
        return 0.
    values = logits[:count].log_softmax(0)
    return float(-(values.exp() * values).sum()) / math.log(count)


def learn(x, y):
    x = np.asarray(x)
    model = train_selector(x, np.asarray(y)[:, None])
    w = np.asarray(model['coef'])[:, 0]
    b = model['bias'][0]
    scores = x @ w + b
    return dict(weights=w.tolist(), bias=b, cutoff=float(np.median(scores)),
                training_full_share=float(np.mean(scores >= np.median(scores))))


@torch.inference_mode()
def fit(trainer, source, prior, output):
    receipt = board_select.verify(trainer, source)
    board.runner.configure_torch()
    base = board.search.read_json(prior / 'fit.json')
    if base['weights_sha256'] != receipt['weights_sha256']['layered']:
        raise ValueError('changed weights')
    model = board_select.load(source / 'layered.pt', False)
    local = self_only(model)
    x, y, training = [], [], {}
    for name in ('board', 'search'):
        path = prior / f'{name}.jsonl'
        expected = base['receipts'][name]
        if board.pack.sha256(path) != expected['sha256']:
            raise ValueError('changed teacher export')
        counts, slots = Counter(), {}
        with path.open() as stream:
            for row in board.runner.decision_rows(stream):
                if name == 'search':
                    board.search.validate_observation(row, training=True)
                key = board.runner.unit_key(row)
                label = row.pop('teacher')
                count = len(row['actions'])
                if not 0 <= label < count:
                    raise ValueError('illegal teacher')
                state, prior_cues = slots.get(key, (None, None))
                frame = build_frame(row)
                values, mean = observe(frame, count, prior_cues)
                batch = Frame(*(v.unsqueeze(0) for v in frame))
                full, next_state = model(batch, 1, state)
                slots[key] = next_state, (*mean, uncertainty(full[0], count))
                counts['records'] += 1
                if count == 1 or row.get('forced', False):
                    continue
                cheap, _ = local(batch, 1, state)
                benefit = int(full.argmax() == label) - int(cheap.argmax() == label)
                x.append(values)
                y.append(benefit)
                counts['used'] += 1
                counts[{-1: 'local_better', 0: 'tie', 1: 'full_better'}[benefit]] += 1
        if counts['records'] != expected['records']:
            raise ValueError('incomplete training data')
        training[name] = dict(counts, sha256=expected['sha256'], games=expected['games'])
    x = np.asarray(x)
    board.write(output / 'fit.json', dict(training=training, train_seeds=base['train_seeds'],
                                          static=learn(x[:, :3], y), observer=learn(x, y),
                                          cues=CUES, penalty=PENALTY,
                                          weights_sha256=receipt['weights_sha256']))


if __name__ == '__main__':
    fit(*map(Path, sys.argv[1:]))
