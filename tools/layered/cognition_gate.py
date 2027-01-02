"""Route work with pre-association signals, on the same shifted pilot cohorts."""
import argparse
import json
from pathlib import Path
import sys

import numpy as np

from cognition_state import PANELS, PHASES, collect, observe, prepare
from compare import calibrate, evaluate
from reorg_eval import benchmark
from routing import Routed
from topology_pilot import Topology

BUDGET = .20


def design(x):
    return np.column_stack((x, x*x, x[:, 3:4]*x[:, [0, 1, 2, 4, 5]], np.ones(len(x))))


def learn(data):
    cues = data["cues"].astype(float)
    center, scale = cues.mean(0), cues.std(0).clip(min=.001)
    x = design((cues-center)/scale)
    y = data["change"].astype(float)
    return center, scale, np.linalg.solve(x.T@x+4*np.eye(x.shape[1]), x.T@y)


def estimate(mode, model, cues):
    if mode == "surprise":
        return cues[:, 4]
    if mode == "ambiguity":
        return cues[:, 3]
    center, scale, beta = model
    return design((cues-center)/scale)@beta


def capture(y, scores):
    """Tie-neutral recall at a fixed ranking depth, independent of live thresholds."""
    n = int(len(y)*BUDGET)
    edge = np.partition(scores, -n)[-n]
    better, tied = scores > edge, scores == edge
    return (y[better].sum()+(n-better.sum())*y[tied].mean())/max(1, y.sum())


class Observer(Topology):
    def __init__(self, task, weights, cut, forecast, model, mode, threshold):
        super().__init__(task, weights)
        self.reference, self.forecast, self.model = cut, forecast, model
        self.method, self.threshold = mode, threshold

    def counts(self):
        return Routed.counts(self)

    def __call__(self, x, mask, state):
        z, h, _, early = self.direct(x, mask, state)
        active = mask.sum(1) > 1
        if self.method == "ambiguity":
            q = early.copy()
            if self.vigil:
                q[:, 0] += self.reference
            top = np.partition(q, -2, axis=1)[:, -2:]
            score = 1/(1+top[:, 1]-top[:, 0])
        elif self.method == "surprise":
            old = np.zeros_like(h) if state is None else state
            pred = old @ self.forecast[:-1]+self.forecast[-1]
            score = np.sqrt(np.mean((z-pred)**2, axis=(1, 2)))
        else:
            cues = observe(self, z, h, state, early, self.reference, self.forecast)
            score = estimate(self.method, self.model, cues)
        selected = score >= self.threshold
        if not self.vigil:
            # Retain full STOP and ambiguity checks. These consume budget too.
            top = np.partition(early, -2, axis=1)[:, -2:]
            selected |= top[:, 1]-top[:, 0] <= self.p["studio_margins"][early.argmax(1)//5]
        selected &= active
        if selected.any():
            if selected.all():
                early += self.refine(z, h)
            else:
                early[selected] += self.refine(z[selected], h[selected])
            early[~mask] = -1.e9
        self.active += int(active.sum())
        self.selected += int(selected.sum())
        return early, h


def experiment(core, task, seed, prepared, other):
    actor, cut, forecast, train = prepared
    w = actor.p
    base = learn(train)
    source = learn(other[-1])
    transferred = (*base[:2], source[2])
    actors = {a: Routed(task, w, a) for a in ("light", "always", "selective")}
    models = dict(ambiguity=base, surprise=base, observer=base, transfer=transferred)
    details = {}
    for mode, model in models.items():
        scores = estimate(mode, model, train["cues"])
        threshold = float(np.quantile(scores, 1-BUDGET))
        actors[mode] = Observer(task, w, cut, forecast, model, mode, threshold)
        details[mode] = dict(threshold=threshold, capture=[])
    for s in PANELS:
        test = collect(core, task, actor, cut, forecast, s, 1024, True)
        for mode, model in models.items():
            score = estimate(mode, model, test["cues"])
            details[mode]["capture"].append(capture(test["change"], score))
    cuts = {k: calibrate(core, a) if actor.vigil else None for k, a in actors.items()}
    times = benchmark(core, task, actors, cuts, seed)
    rows = {}
    for name, candidate in actors.items():
        candidate.reset_counts()
        panels = [evaluate(core, task, candidate, s, cuts[name]) for s in PANELS]
        rows[name] = dict(panels=panels, **candidate.counts(), **times[name], cutoff=cuts[name])
    if any(len({rows[a]["panels"][i]["cohort"] for a in rows}) != 1 for i in range(len(PANELS))):
        raise ValueError("mismatched sessions")
    return dict(seed=seed, task=task, fingerprint=core.fingerprint(w),
                model=[a.tolist() for a in base], source=source[2].tolist(), details=details, arms=rows)


def main(args):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]/"rl-pilot"))
    import train_rl as core
    for seed in core.FIT_SEEDS:
        prepared = [prepare(core, task, seed, args.cache, args.prior) for task in PHASES]
        for i, task in enumerate(PHASES):
            result = experiment(core, task, seed, prepared[i], prepared[1-i])
            (args.out/f"gate-{task}-{seed}.json").write_text(json.dumps(result, allow_nan=False)+"\n")
            print(task, seed, flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--cache", type=Path)
    parser.add_argument("--prior", type=Path)
    args = parser.parse_args()
    args.out.mkdir(exist_ok=True, parents=True)
    main(args)
