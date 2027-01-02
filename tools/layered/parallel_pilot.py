"""Paired tests of parallel prediction and late attention on frozen routed models."""
import argparse
from pathlib import Path
import sys
import json

import numpy as np

from compare import calibrate, decide, evaluate, fit_reference
from primitives import combine
from routing import Routed, fit, features
from routing_run import cost


# Unused by all previous routing panels. No test scores select the policy.
PANEL = (491621, 491622, 491623)
ARMS = ("light", "always", "selective", "equal", "parallel", "gated", "reset")


class Parallel(Routed):
    """Read shared perception and memory once. Compare independent readouts."""

    def __init__(self, task, weights, variant, *, executor=None):
        if variant not in ("parallel", "gated", "equal", "reset"):
            raise ValueError("unknown parallel variant")
        super().__init__(task, weights, "selective" if variant == "gated" else "always")
        if executor is not None and variant == "gated":
            raise ValueError("gating needs local scores first")
        self.executor = executor
        self.variant = variant

    def reset_counts(self):
        super().reset_counts()
        self.disagreements = self.total_weight = 0

    def counts(self):
        return dict(**super().counts(), disagreements=self.disagreements,
                    local_share=self.total_weight / max(1, self.selected))

    def __call__(self, x, mask, state):
        z = self.encode(x)
        h = self.memory(z, None if self.variant == "reset" else state)
        active = mask.sum(1) > 1
        # Both decoders read immutable representations. The caller owns the
        # bounded pool and keeps it warm across decisions. Never submit a
        # gated batch before the gate has selected the graph rows.
        pending = None
        if self.executor is not None and active.any():
            pending = self.executor.submit(self.refine, z[active], h[active])
        pool = h.mean(1)
        local = self.order(self.linear(h, "early"),
                           self.linear(pool, "early_stop") + (4. if self.vigil else 0.))
        local[~mask] = -1e9
        use = active
        if self.guarded:
            top = np.partition(local, -2, axis=1)[:, -2:]
            use = active & (top[:, 1] - top[:, 0] <= self.limits[local.argmax(1) // 5])
        elif self.mode == "selective":
            use = active & (features(local, mask, pool) @ self.p["gate"] > self.p["cut"])
        self.active += int(active.sum())
        n = int(use.sum())
        self.selected += n
        if n:
            direct = local[use]
            # Freeze the existing full decoder, including its learned residual.
            residual = pending.result() if pending is not None else self.refine(z[use], h[use])
            graph = direct + residual
            graph[~mask[use]] = -1e9
            self.disagreements += int((direct.argmax(1) != graph.argmax(1)).sum())
            if self.variant == "equal":
                local[use] = (direct + graph) * .5
                self.total_weight += n * .5
            else:
                decision = combine(direct, graph, mask[use])
                local[use] = decision.scores
                self.total_weight += float(decision.local_weight.sum())
        return local, h


def run(core, task, seed, baseline):
    if baseline:
        predict, weights, _ = fit_reference(core, task, "hybrid", seed)
        actors = {"nightly_hybrid": predict}
    else:
        weights, _ = fit(core, task, seed)
        actors = {a: (Routed if a in ARMS[:3] else Parallel)(task, weights, a) for a in ARMS}
    rows = []
    for arm, actor in actors.items():
        cut = calibrate(core, actor) if task == "vigil" else None
        if not baseline:
            actor.reset_counts()
        def checked(x, mask, state):
            scores, state = actor(x, mask, state)
            action = decide(scores, mask, cut)
            if not mask[np.arange(len(x)), action].all():
                raise ValueError("illegal choice")
            return scores, state
        tests = [evaluate(core, task, checked, s, cut) for s in PANEL]
        counts = {} if baseline else actor.counts()
        rows.append(dict(task=task, seed=seed, arm=arm, cutoff=cut, tests=tests,
                         fingerprint=core.fingerprint(weights), **counts,
                         **cost(core, task, actor, cut)))
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("task", choices=("workstation", "vigil"))
    parser.add_argument("--nightly", type=Path, help="pinned nightly tools/rl-pilot directory")
    parser.add_argument("--out", type=Path, default=Path(".agent-scratch/parallel"))
    args = parser.parse_args()
    path = args.nightly or Path(__file__).resolve().parents[1] / "rl-pilot"
    sys.path.insert(0, str(path.resolve()))
    import train_rl as core
    args.out.mkdir(parents=True, exist_ok=True)
    tag = "-nightly" if args.nightly else ""
    dest = args.out / (args.task + tag + ".json")
    rows = []
    for seed in core.FIT_SEEDS:
        rows.extend(run(core, args.task, seed, bool(args.nightly)))
        print(args.task, tag, seed, flush=True)
        dest.write_text(json.dumps(rows, allow_nan=False) + "\n")


if __name__ == "__main__":
    main()
