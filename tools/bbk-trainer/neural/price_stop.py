"""Offline continuation policy. Only public, already acquired statistics enter choose()."""

from dataclasses import dataclass
import numpy as np
import json
from pathlib import Path

BUDGETS = (1, 5, 10, 25, 50, 75, 100)
PRICES = {"evidence": 0.35, "balanced": 0.8, "frugal": 1.25}
WEIGHTS = (0.40, 0.45, 0.15)  # CPU, decoded input, retained evidence


def family(domain):
    if domain in ("infil", "kingdoms"):
        return "bbk"
    if domain.startswith("drift_"):
        return "stream"
    return "table"


def source(domain):
    return "seattle" if domain.startswith("seattle_") else domain


@dataclass(frozen=True)
class Public:
    pct: int
    capacity: int
    signals: int
    seen: int
    cpu_ns: int
    obs_bytes: int
    retained: int


def features(rows):
    r = rows[-1]
    prev = rows[-2] if len(rows) > 1 else None
    n = r.seen - (prev.seen if prev else 0)
    recent = r.signals - (prev.signals if prev else 0)
    # No target totals or unobserved outcomes. Alarms include false positives.
    return [
        1.0,
        min(1.0, r.signals / max(r.seen, 1)),
        min(1.0, recent / max(n, 1)),
        min(1.0, r.signals / 5.0),
    ]


class Policy:
    """Ridge estimates of future yield and three marginal resource demands.

    One four-output head for every pair of early exit and later checkpoint.
    Demand is fit in units per available target. Reference scales use only
    training trajectories. Prices are preferences, not financial quotes.
    """

    def __init__(self, kind, scale, heads):
        self.kind = kind
        self.scale = scale
        self.heads = heads

    def dump(self):
        return json.dumps(vars(self), separators=(",", ":"), allow_nan=False).encode()

    @classmethod
    def fit(cls, kind, examples):
        if not examples:
            raise ValueError("no training paths")
        ends = np.array(
            [
                [
                    x[-1].cpu_ns / x[-1].capacity,
                    x[-1].obs_bytes / x[-1].capacity,
                    x[-1].retained,
                ]
                for x, _ in examples
            ]
        )
        # Raw table observations are priced per target value even if side
        # channels are expensive. A stream uses one reading per four ticks.
        scale = np.median(ends, axis=0).tolist()
        if kind != "bbk":
            scale[1] = 8 if kind == "table" else 2
        if min(scale) <= 0:
            raise ValueError("invalid reference")
        proto = cls(kind, scale, [])
        for i in range(6):
            X = np.asarray([features(x[: i + 1]) for x, _ in examples])
            A = np.linalg.solve(X.T @ X + np.diag([0.0, 2.0, 2.0, 2.0]), X.T)
            heads = []
            for j in range(i + 1, 7):
                Y = []
                for x, y in examples:
                    before = proto.units(x[i])
                    after = proto.units(x[j])
                    Y.append([y[j] - y[i]] + [b - a for a, b in zip(before, after)])
                heads.append((A @ np.asarray(Y)).tolist())
            proto.heads.append(heads)
        return proto

    def units(self, r):
        return (
            r.cpu_ns / (self.scale[0] * r.capacity),
            r.obs_bytes / (self.scale[1] * r.capacity),
            r.retained / self.scale[2],
        )

    def cost(self, r):
        return sum(w * x for w, x in zip(WEIGHTS, self.units(r)))

    def bid(self, rows):
        i = len(rows) - 1
        if i < 0 or tuple(x.pct for x in rows) != BUDGETS[: i + 1]:
            raise ValueError("out-of-order checkpoints")
        if i == 6:
            return 0.0
        f = features(rows)
        r = rows[-1]
        old = rows[-2] if i else None
        # Online CPU meter. Bounded correction to fold-specific estimates.
        rate = (r.cpu_ns - (old.cpu_ns if old else 0)) / max(
            1, r.seen - (old.seen if old else 0)
        )
        nominal = self.scale[0] * (4 if self.kind == "stream" else 1)
        factor = 0.5 + 0.5 * min(2.0, max(0.5, rate / nominal))
        best = 0.0
        for head in self.heads[i]:
            gain, cpu, obs, retained = (
                sum(v * t for v, t in zip(f, col)) for col in zip(*head)
            )
            cost = (
                WEIGHTS[0] * max(0.0, cpu) * factor
                + WEIGHTS[1] * max(0.0, obs)
                + WEIGHTS[2] * max(0.0, retained)
            )
            best = max(best, max(0.0, gain) / max(cost, 1e-9))
        return best

    def choose(self, rows, price):
        """True requests a further stage. Stop is absorbing in the driver."""
        if not np.isfinite(price) or price < 0:
            raise ValueError("invalid price")
        return len(rows) < 7 and self.bid(rows) > price


def plateau(rows):
    if rows[-1].pct < 25:
        return True
    if rows[-1].pct == 100:
        return False
    r, p = rows[-1], rows[-2]
    return (r.signals - p.signals) / max(1, r.seen - p.seen) > 0.5 * r.signals / max(
        1, r.seen
    )
