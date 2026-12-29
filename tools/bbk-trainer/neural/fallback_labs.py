"""Single-step scoring for the offline Kingdoms and Infiltration fallback experiment."""
import torch
from torch.nn import functional as F

from controlled_rank_protocol import UTILITY_WEIGHTS
from labs_scenarios import STOP, WAIT


def prepare(candidates, logits, features, legal):
    """Retain probabilities and immediate utility until the routing decision."""
    probabilities = logits.sigmoid()
    values = probabilities.flatten().tolist()
    stop = next(c for c in candidates if c.action_id == STOP)
    hits, misses, budget, _, pending = stop.features[9:14]
    visible = sorted((values[c.action_id] for c in candidates
                      if c.action_id not in (STOP, WAIT)), reverse=True)
    first, second = (visible + [0., 0.])[:2]
    cues = (1., budget, pending, hits, misses, values[STOP], first, first - second,
            sum(visible) / 10, pending * (1 - first), float(first < .15), float(pending > 0))
    w = UTILITY_WEIGHTS
    immediate = w["false_probe"] + (w["hit"] - w["false_probe"]) * probabilities
    immediate[..., WAIT] = w["wait"]
    immediate[..., STOP] = (probabilities[..., STOP] * w["null_no_probe"]
                            * (features[..., STOP, 9:11].sum(-1) == 0))
    return cues, probabilities, immediate.masked_fill(~legal, -torch.inf)


def continue_plan(model, features, legal, evidence, probabilities, immediate):
    """Compute just the continuation. Never mutate the student's inputs."""
    available = probabilities.masked_fill(~legal, 0.)
    available[..., WAIT:] = 0.
    top = available.topk(2).values
    other = torch.where(available == top[..., :1], top[..., 1:], top[..., :1])
    inputs = torch.cat((evidence, features[..., 11:14], probabilities.unsqueeze(-1),
                        other.unsqueeze(-1),
                        (available.sum(-1, keepdim=True) - available).unsqueeze(-1)), -1)
    value = F.softplus(model.future(inputs).squeeze(-1))
    return (immediate + value * (features[..., 11] > .251)
            * (features[..., 15] == 0)).masked_fill(~legal, -torch.inf)
