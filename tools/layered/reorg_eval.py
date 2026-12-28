"""Fresh paired trials and CPU measurements on recorded active observations."""
import argparse
import json
from pathlib import Path
import sys
from time import thread_time_ns

import numpy as np

from compare import calibrate, decide, evaluate, fit_reference

PANELS = (695611, 695612, 695613)


def benchmark(core, task, actors, cuts, seed):
    # Same active observations for every actor. Never feed comparison actions
    # back into this separate timing workload. Report per-call thread CPU.
    env = core.make(task, 695600, 192, True)
    x, m = env.reset()
    bank = []
    for _ in range(env.horizon):
        bank.append((x.copy(), m.copy()))
        x, m, *_ = env.step(m.argmax(1))
    times = {k: [] for k in actors}
    names = list(actors)
    for i in range(env.n):
        offset = (seed+i) % len(names)
        for k in names[offset:] + names[:offset]:
            actor, cut = actors[k], cuts[k]
            state = None
            for obs, legal in bank:
                x, mask = obs[i:i+1], legal[i:i+1]
                if mask.sum() <= 1:
                    break
                start = thread_time_ns()
                logits, state = actor(x, mask, state)
                decide(logits, mask, cut)
                elapsed = (thread_time_ns()-start)*1.e-6
                if i >= 16:
                    times[k].append(elapsed)
    return {k: dict(cpu_mean_ms=np.mean(v), cpu_p50_ms=np.median(v),
                    cpu_p95_ms=np.percentile(v, 95), timed=len(v)) for k, v in times.items()}


def main(args):
    sys.path.insert(0, str(args.nightly or Path(__file__).resolve().parents[1]/"rl-pilot"))
    import train_rl as core
    args.out.mkdir(parents=True, exist_ok=True)
    task = args.task
    rows = []
    fname = task+("-nightly" if args.nightly else "")+".json"
    for seed in core.FIT_SEEDS:
        if args.nightly:
            actor, weights, _ = fit_reference(core, task, "hybrid", seed)
            actors = {"nightly": actor}
            trained = {}
        else:
            from reorg_pilot import suite
            actors, weights, trained = suite(core, task, seed, args.cache)
        digest = core.fingerprint(weights)
        if args.previous:
            old = json.loads((args.previous/fname).read_text())
            if {r["fingerprint"] for r in old if r["seed"] == seed} != {digest}:
                raise ValueError("different reference weights")
        cuts = {k: calibrate(core, a) if task == "vigil" else None for k, a in actors.items()}
        for a in actors.values():
            if hasattr(a, "record"):
                a.record = False
        times = benchmark(core, task, actors, cuts, seed)
        for name, actor in actors.items():
            if hasattr(actor, "record"):
                actor.record = True
            if hasattr(actor, "reset_counts"):
                actor.reset_counts()
            tests = [evaluate(core, task, actor, s, cuts[name]) for s in PANELS]
            rows.append(dict(task=task, seed=seed, arm=name, tests=tests, cutoff=cuts[name],
                             fingerprint=digest, **times[name],
                             training=trained if name == "reorganize" else {},
                             counts=actor.counts() if hasattr(actor, "counts") else {}))
        (args.out/fname).write_text(json.dumps(rows, allow_nan=False)+"\n")
        print(task, seed, flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("task", choices=("workstation", "vigil"))
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--previous", type=Path, help="Verify prior pilot fingerprints")
    parser.add_argument("--cache", type=Path, help="Optional exact fit cache")
    parser.add_argument("--nightly", type=Path, help="Isolated nightly pilot directory")
    args = parser.parse_args()
    if args.cache and not args.previous:
        parser.error("cached fits require --previous")
    main(args)
