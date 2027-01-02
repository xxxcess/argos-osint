"""Five-primitive inference: preserve direct evidence during graph reasoning.

Adapters perform perception, causal memory and association in their own
observation space. Their prediction heads share one legal action vocabulary.
This final attention operation works only within a decision, never across
examples. Parallel refers to independent pathways, not CPU scheduling.
"""
from typing import NamedTuple

import numpy as np


class Decision(NamedTuple):
    scores: np.ndarray
    local_weight: np.ndarray


def _margin(logits, mask):
    valid = np.where(mask, logits, -np.inf)
    if valid.shape[-1] < 2:
        return np.zeros(valid.shape[:-1], dtype=np.float32)
    top = np.partition(valid, -2, axis=-1)[..., -2:]
    return np.minimum(top[..., 1] - top[..., 0], 8.0)


def combine(local, group, legal):
    """Attend to legal action margins with a floor of 20% on each path.

    The paths must use comparable logit units. Their margins are proxies for
    decisiveness, not calibrated probabilities. A forced choice splits evenly.
    Illegal padding never influences a score, even if its input is NaN.
    """
    a, b = (np.asarray(x, dtype=np.float32) for x in (local, group))
    mask = np.asarray(legal, dtype=bool)
    if not a.ndim or a.shape != b.shape or a.shape != mask.shape:
        raise ValueError("matching action arrays required")
    if not mask.any(axis=-1).all():
        raise ValueError("empty legal action set")
    if (mask & ~(np.isfinite(a) & np.isfinite(b))).any():
        raise ValueError("non-finite legal prediction")
    delta = _margin(a, mask) - _margin(b, mask)
    weight = np.asarray(0.5 + 0.3 * np.tanh(delta / 2), dtype=np.float32)
    scores = (weight[..., None] * np.where(mask, a, 0)
              + (1 - weight[..., None]) * np.where(mask, b, 0))
    return Decision(np.where(mask, scores, -np.inf), weight)
