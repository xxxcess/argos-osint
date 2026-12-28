"""Optional exact dispatch optimization for a single online session."""
import argparse
from bisect import bisect_left
import json
from pathlib import Path
import sys

import numpy as np

from compare import decide
from reorg_eval import benchmark
from reorg_pilot import Session, SWITCH, ROUTES
from routing import Routed
from topology_pilot import Topology


def compile_actor(task, weights, values, cut, mode):
    """Erase the selector entirely when the cheap route always wins."""
    if np.all(values.argmax(1) == 0):
        return Routed(task, weights, "light" if task == "vigil" else "selective")
    return Online(task, weights, values, cut, mode)


class Online(Topology):
    def __init__(self, task, weights, values, cut, mode):
        super().__init__(task, weights)
        if mode not in ("opening", "rescore", "reorganize"):
            raise ValueError(mode)
        self.policy, self.cut = mode, cut
        self.winner = values.argmax(1).tolist()
        self.next = [[b if row[b]-row[i] > SWITCH[b] else i for i in range(len(ROUTES))]
                     for row, b in zip(values, self.winner, strict=True)]

    def __call__(self, x, mask, state):
        if len(x) != 1:
            raise ValueError("expected one observation")
        z, h, _, q = self.direct(x, mask, None if state is None else state[0])
        if self.vigil:
            margin = q[0, 1:].max()-q[0, 0]-self.cut
            key = bisect_left((-4., -2., -1., -.5, 0., .5, 1.5), float(margin))
            key += 8*int(x[0, 8]+2*x[0, 9])
            forced = False
        else:
            gap = np.subtract(*sorted(q[0].tolist(), reverse=True)[:2], dtype=np.float32)
            family = int(q[0].argmax())//5
            key = 8*family+bisect_left((.25, .5, 1., 1.5, 2., 3., 5.), float(gap))
            forced = gap <= self.p["studio_margins"][family]
        active = int(mask.sum()) > 1
        if state is None:
            choice, age, last = self.winner[key], 1, key
        else:
            _, choice, age, last = state
            old = choice
            if active and not forced:
                if self.policy == "rescore":
                    choice = self.winner[key]
                elif self.policy == "reorganize" and age >= 2 and key != last:
                    choice = self.next[key][choice]
                    last = key
            age = age+int(active) if choice == old else 1
        if active:
            if forced or choice == 2:
                q += self.refine(z, h)
            elif choice == 1:
                proposal = q+self.hub(z, h)
                proposal[~mask] = -1e9
                q = q+self.refine(z, h) if not self.vigil and proposal.argmax() == 10 else proposal
            q[~mask] = -1e9
        return q, (h, choice, age, last)


def verify(core, task, original, online, cut):
    env = core.make(task, 695699, 64, True)
    x, legal = env.reset()
    state = None
    states = [None]*env.n
    for _ in range(env.horizon):
        q, state = original(x, legal, state)
        for i in range(env.n):
            one, states[i] = online(x[i:i+1], legal[i:i+1], states[i])
            np.testing.assert_allclose(one[0], q[i], atol=1e-5)
            if isinstance(online, Online) and states[i][1] != state[1][0][i]:
                raise ValueError("route mismatch")
        x, legal, *_ = env.step(decide(q, legal, cut))


def run(folder, cache):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]/"rl-pilot"))
    import train_rl as core
    from routing import fit
    results = []
    for task in ("workstation", "vigil"):
        rows = json.loads((folder/(task+".json")).read_text())
        for seed in core.FIT_SEEDS:
            ref = {r["arm"]: r for r in rows if r["seed"] == seed}
            if cache is None:
                w, _ = fit(core, task, seed)
            else:
                with np.load(cache/f"{task}-{seed}.npz", allow_pickle=False) as f:
                    w = dict(f)
            if core.fingerprint(w) != ref["selective"]["fingerprint"]:
                raise ValueError("different model")
            info = ref["reorganize"]["training"]
            values, cut = np.array(info["values"]), info["reference_cut"]
            actors = {"selective": Routed(task, w, "selective"), "local": Routed(task, w, "light")}
            cuts = {a: ref[a]["cutoff"] for a in actors}
            for mode in ("opening", "rescore", "reorganize"):
                original = Session(task, w, values, cut, mode)
                fast = compile_actor(task, w, values, cut, mode)
                verify(core, task, original, fast, ref[mode]["cutoff"])
                actors[mode] = fast
                cuts[mode] = ref[mode]["cutoff"]
                if mode == "reorganize":
                    original.record = False
                    actors["unoptimized"] = original
                    cuts["unoptimized"] = cuts[mode]
            results.append(dict(task=task, seed=seed,
                                dispatch=type(actors["reorganize"]).__name__,
                                timing=benchmark(core, task, actors, cuts, seed)))
            print(task, seed, flush=True)
    (folder/"online.json").write_text(json.dumps(results, allow_nan=False, indent=2)+"\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--cache", type=Path)
    args = parser.parse_args()
    run(args.folder, args.cache)
