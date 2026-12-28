"""Train a one-step neural gain and CPU quote on disjoint BBK cases."""

import json
import time
import numpy as np
from resource_labs import STOP, WAIT, argmax, shared_gate, b, c


def features(cs, scores):
    ordered = sorted(scores, key=lambda k: (-scores[k], k))
    best, second = ordered[:2]
    f = next(q.features for q in cs if q.action_id == best)
    p = scores[best]
    return [
        1.0,
        len(scores) / 10,
        p,
        scores[second],
        p - scores[second],
        p * (1 - p),
        *f[:14],
    ]


def priority(q):
    _, deviation, link, breadth, novelty, persistence, _, _, recent = q.features[:9]
    # Short-lived sparse anomalies and broad persistent shifts compete
    # for the same reserve. Require corroboration in either case.
    rare = novelty * (1 - breadth) * (0.5 * deviation + 0.5 * link)
    drift = persistence * breadth * deviation * recent
    return max(rare, drift)


class Router:
    def __init__(self, weights, examples, price=0.002):
        self.weights = weights
        self.examples = examples
        self.price = price

    def buy(self, cs, scores):
        if len(scores) < 2:
            return False
        gain, ms = np.asarray(features(cs, scores)) @ self.weights
        return gain > self.price * max(0.1, ms)

    def save(self, path):
        path.write_text(
            json.dumps(
                dict(
                    weights=self.weights.tolist(),
                    examples=self.examples,
                    price=self.price,
                )
            )
        )

    @classmethod
    def fit(cls, pool, model, rank, back):
        if not pool or any(s.split != "train" for s in pool):
            raise ValueError("training cases required")
        x, y = [], []
        for s in pool:
            e = s.new_episode()
            hist = []
            while not e.done:
                cs = e.observe()
                a = shared_gate(s.domain, cs, hist, fixed_work=True)
                if a is None:
                    choices = [q for q in cs if q.action_id not in (WAIT, STOP)]
                    scores = dict(
                        zip(
                            [q.action_id for q in choices],
                            model.score([q.features[:8] for q in choices]),
                            strict=True,
                        )
                    )
                    a = argmax(scores)
                    if len(scores) > 1:
                        start = time.process_time_ns()
                        neural, _ = c.public_rank(
                            rank,
                            c.SPECS["moe"],
                            cs,
                            hist,
                            None,
                            b.observation_frame,
                            back,
                        )
                        alternative = argmax(neural)
                        ms = (time.process_time_ns() - start) / 1e6
                        x.append(features(cs, scores))
                        y.append(
                            [
                                int(s._items[alternative].target)
                                - int(s._items[a].target),
                                ms,
                            ]
                        )
                hist.append((a, e.step(a).hit))
        X = np.array(x)
        penalty = 2 * np.eye(X.shape[1])
        penalty[0, 0] = 0
        return cls(np.linalg.solve(X.T @ X + penalty, X.T @ np.array(y)), len(x))


def reserve(heap, visible, stats):
    # Reuse the screened pool. No new evidence is opened by this search.
    pick = None
    for pos, (_, _, i) in enumerate(heap):
        for q in visible[i]:
            if q.action_id not in stats[i]:
                continue
            value = priority(q)
            if value < 0.20:
                continue
            candidate = (value + 0.35 * stats[i][q.action_id], -i, -q.action_id, pos)
            if pick is None or candidate > pick:
                pick = candidate
    if pick is None:
        return None
    return pick[-1], -pick[2]
