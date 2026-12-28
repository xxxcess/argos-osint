"""Offline bounded summaries and a cheap scheduler. No product activation."""

import json, math, struct
from pathlib import Path
import numpy as np


class Memory:
    """Fixed payload. Only the most recent 16 positive receipt IDs survive."""

    _fmt = struct.Struct("<QQddddQ16Q")
    __slots__ = ("n", "missing", "mean", "m2", "fast", "slow", "hits", "ids")

    def __init__(self):
        self.n = self.missing = self.hits = 0
        self.mean = self.m2 = self.fast = self.slow = 0.0
        self.ids = [0] * 16

    def add(self, index, value, hit=False):
        if not 0 <= index < 2**64 or int(index) != index:
            raise ValueError("invalid receipt")
        v = float(value)
        if not math.isfinite(v):
            self.missing += 1
        else:
            self.n += 1
            diff = v - self.mean
            self.mean += diff / self.n
            self.m2 += diff * (v - self.mean)
            if self.n == 1:
                self.fast = self.slow = v
            else:
                self.fast += 0.4 * (v - self.fast)
                self.slow += 0.05 * (v - self.slow)
        if hit:
            self.ids[self.hits % 16] = int(index)
            self.hits += 1

    @property
    def std(self):
        return math.sqrt(max(0.0, self.m2 / self.n)) if self.n else float("nan")

    def snapshot(self):
        return self._fmt.pack(
            self.n,
            self.missing,
            self.mean,
            self.m2,
            self.fast,
            self.slow,
            self.hits,
            *self.ids
        )

    @classmethod
    def restore(cls, payload):
        m = cls()
        m.n, m.missing, m.mean, m.m2, m.fast, m.slow, m.hits, *m.ids = cls._fmt.unpack(
            payload
        )
        return m


# Fixed quadratic terms in the serialized eight-cue weight order.
_PAIR_I, _PAIR_J = np.triu_indices(8)


class Allocator:
    """Model fit to two simulator domains. Does not read private outcomes at inference."""

    def __init__(self, w, b, nonlinear):
        self.w = np.asarray(w, dtype=float)
        self.b = float(b)
        self.nonlinear = nonlinear
        if (
            self.w.shape != ((44 if nonlinear else 8),)
            or not np.isfinite(self.w).all()
            or not math.isfinite(self.b)
        ):
            raise ValueError("invalid weights")

    def score(self, x):
        X = self.expand(x, self.nonlinear)
        return 1 / (1 + np.exp(-np.clip(X @ self.w + self.b, -40, 40)))

    @staticmethod
    def expand(x, nonlinear):
        x = np.asarray(x, dtype=float)
        if (
            x.ndim != 2
            or x.shape[1] != 8
            or not np.isfinite(x).all()
            or np.any((x < 0) | (x > 1))
        ):
            raise ValueError("eight normalized public cues required")
        if not nonlinear:
            return x
        return np.column_stack([x, x[:, _PAIR_I] * x[:, _PAIR_J]])

    def save(self, path):
        Path(path).write_text(
            json.dumps(
                dict(w=self.w.tolist(), b=self.b, nonlinear=self.nonlinear), indent=2
            )
            + "\n"
        )

    @classmethod
    def load(cls, path):
        return cls(**json.loads(Path(path).read_text()))

    @classmethod
    def fit(cls, pop, nonlinear=True):
        from sklearn.linear_model import LogisticRegression
        from labs_scenarios import STOP, WAIT

        X = []
        Y = []
        weights = []
        for s in pop:
            if s.split != "train":
                raise ValueError("training split required")
            for q in s.new_episode().observe():
                if q.action_id in (STOP, WAIT):
                    continue
                X.append(q.features[:8])
                Y.append(s._items[q.action_id].target)
                weights.append(
                    2.0
                    if nonlinear
                    and s.family
                    in ("missingness", "drift", "sparse", "partial_attribution")
                    else 1.0
                )
        x = cls.expand(X, nonlinear)
        mean = x.mean(0)
        std = x.std(0).clip(0.001)
        model = LogisticRegression(C=0.25, max_iter=400).fit(
            (x - mean) / std, Y, sample_weight=weights
        )
        w = model.coef_[0] / std
        return cls(w, model.intercept_[0] - mean @ w, nonlinear)
