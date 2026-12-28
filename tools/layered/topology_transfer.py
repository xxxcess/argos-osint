"""Task alignment and cross-task gate transfer, keeping target actor weights fixed."""
import argparse
import json
from pathlib import Path
import sys

import numpy as np

from compact import sigmoid, silu
from compare import evaluate, calibrate
from topology_eval import measure, TEST
from topology_pilot import Topology
from routing import fit

# A hub, nearest peer, ring and mixture are different on Studio's five lenses.
# With two Vigil channels the ring and nearest peer collapse to full connectivity.
BANK = ("local", "hub", "nearest", "ring", "hub_nearest", "dense")


def descriptors(h, scores, legal):
    """Permutation-invariant descriptors, with no model-specific hidden axes."""
    length = np.linalg.norm(h, axis=-1) / h.shape[-1]**.5
    top = np.partition(scores, -2, axis=1)[:, -2:]
    gap = np.clip((top[:, 1]-top[:, 0])/8., 0., 1.)
    return np.column_stack((np.ones(len(h)), length.mean(1), length.std(1),
                            gap, gap*gap, legal.mean(1), h.std(1).mean(1)))


def adjacency(h, name):
    n = h.shape[1]
    idx = np.arange(n)
    if name == "ring":
        return np.eye(n, dtype=h.dtype)[(idx+1) % n][None]
    distance = ((h[:, :, None]-h[:, None, :])**2).sum(-1)
    distance[:, idx, idx] = np.inf
    near = np.eye(n, dtype=h.dtype)[distance.argmin(-1)]
    if name == "nearest":
        return near
    if name != "hub_nearest":
        raise ValueError(name)
    hub = np.eye(n, dtype=h.dtype)[(h*h).sum(-1).argmax(1)]
    star = hub[:, None, :] * (1.-np.eye(n, dtype=h.dtype)) / (n-1)
    return (star+near)*.5


class Bank(Topology):
    def __init__(self, task, weights, route):
        super().__init__(task, weights)
        self.route = route

    def reset_counts(self):
        super().reset_counts()
        self.routes = np.zeros(len(BANK), dtype=np.int64)

    def counts(self):
        return {"routes": dict(zip(BANK, self.routes.tolist()))}

    def residual(self, z, h, name):
        if name == "hub":
            return self.hub(z, h)
        if name == "dense":
            return self.refine(z, h)
        a = adjacency(h, name)
        strength = sigmoid(h @ h.transpose(0, 2, 1) / h.shape[-1]**.5)
        context = z + (a*strength) @ (h @ self.p["message.weight"].T)
        hidden = silu(self.linear(np.concatenate((context, h), -1), "local.0"))
        return self.order(self.linear(hidden, "local.2"), self.linear(context.mean(1), "stop"))

    def __call__(self, x, mask, state):
        z, h, pool, early = self.direct(x, mask, state)
        if isinstance(self.route, str):
            routes = np.full(len(x), BANK.index(self.route))
        else:
            routes = (descriptors(h, early, mask) @ self.route).argmax(1)
        active = mask.sum(1) > 1
        if not self.vigil:
            two = np.partition(early, -2, axis=1)[:, -2:]
            limit = self.p["studio_margins"][early.argmax(1)//5]
            routes[two[:, 1]-two[:, 0] <= limit] = BANK.index("dense")
        q = early.copy()
        for i in np.unique(routes[active]):
            if i:
                ix = active & (routes == i)
                q[ix] += self.residual(z[ix], h[ix], BANK[i])
        q[~mask] = -1e9
        if not self.vigil:
            ix = active & (routes != BANK.index("dense")) & (q.argmax(1) == 10)
            if ix.any():
                q[ix] = early[ix]+self.refine(z[ix], h[ix])
                q[~mask] = -1e9
                routes[ix] = BANK.index("dense")
        self.routes += np.bincount(routes[active], minlength=len(BANK))
        return q, h


def learn(core, task, seed, actor):
    env = core.make(task, 780000+seed, 2048, False)
    x, mask = env.reset()
    state, design, utility = None, [], []
    for _ in range(env.horizon):
        z, state, _, early = actor.direct(x, mask, state)
        use = ~env.done & (mask.sum(1) > 1)
        target = env.oracle_action()
        full = early+actor.refine(z, state)
        if use.any():
            design.append(descriptors(state[use], early[use], mask[use]))
            gain = []
            for name in BANK:
                logits = early[use].copy()
                if name != "local":
                    logits += actor.residual(z[use], state[use], name)
                logits[~mask[use]] = -np.inf
                gain.append(logits[np.arange(len(logits)), target[use]] -
                            np.logaddexp.reduce(logits, axis=1))
            utility.append(np.column_stack(gain)-gain[0][:, None])
        action = np.zeros(env.n, dtype=int) if actor.vigil else np.where(mask, full, -np.inf).argmax(1)
        x, mask, *_ = env.step(action)
    x, y = np.concatenate(design), np.concatenate(utility)
    return np.linalg.solve(x.T@x + np.eye(x.shape[1]), x.T@y)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("seeds", nargs="+", type=int)
    args = parser.parse_args()
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "rl-pilot"))
    import train_rl as core
    for seed in args.seeds:
        tasks = ("workstation", "vigil")
        weights = {t: fit(core, t, seed)[0] for t in tasks}
        gates = {t: learn(core, t, seed, Bank(t, weights[t], "dense")) for t in tasks}
        rows = []
        for task, source in (tasks, tasks[::-1]):
            policies = {k:k for k in BANK}
            policies.update(matched=gates[task], transfer=gates[source])
            for name, route in policies.items():
                actor = Bank(task, weights[task], route)
                cut = calibrate(core, actor) if task == "vigil" else None
                actor.reset_counts()
                tests = [evaluate(core, task, actor, s, cut) for s in TEST]
                rows.append(dict(task=task, seed=seed, arm=name, tests=tests, cutoff=cut,
                                 fingerprint=core.fingerprint(weights[task]),
                                 gate=None if isinstance(route, str) else route.tolist(),
                                 **actor.counts(), **measure(core, task, actor, cut)))
        (args.out/f"bank-{seed}.json").write_text(json.dumps(rows, allow_nan=False)+"\n")
        print(seed, flush=True)


if __name__ == "__main__":
    main()
