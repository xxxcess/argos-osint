"""One source-independent risk quote. Fit on BBK training candidates only."""

from math import ceil, isfinite
import numpy as np
from resource_policy import Allocator
from controlled_rank_protocol import cases


class Risk:
    def __init__(self, model):
        self.model = model

    def risk(self, X):
        x = np.asarray(X, dtype=float)
        p = self.model.score(x)
        # Conservative priority blends a learned hit estimate with uncertainty
        # and residual exposure to rare, persistent or poorly measured signals.
        novelty = x[:, 4] * (1 - x[:, 3])
        persistent = x[:, 5] * x[:, 1]
        exposure = np.maximum.reduce([novelty, persistent, 1 - x[:, 6]])
        return np.clip(0.65 * p + 0.15 * 4 * p * (1 - p) + 0.20 * exposure, 0, 1)

    @staticmethod
    def quota(n, pressure):
        if n < 0 or int(n) != n or not isfinite(pressure) or not 0 <= pressure <= 1:
            raise ValueError("invalid budget or risk")
        floor = ceil(n / 10)
        return min(n, floor + round((ceil(3 * n / 10) - floor) * pressure))


def fit_policies():
    training = cases("train", 1124000, 96)
    return {
        name: Risk(
            Allocator.fit([s for s in training if name == "shared" or s.domain == name])
        )
        for name in ("kingdoms", "infil", "shared")
    }
