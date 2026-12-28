"""Shared CPU and quality protocol. Each reference imports its own pilot environment."""
import argparse
import json
from pathlib import Path
import sys
from time import thread_time_ns

import numpy as np

from compare import calibrate, decide, evaluate, fit_reference

TEST = (591621, 591622, 591623)


def measure(core, task, actor, cut):
    env = core.make(task, 591600, 220, True)
    x, mask = env.reset()
    frames = []
    for _ in range(5):
        frames.append((x, mask))
        x, mask, *_ = env.step(mask.argmax(1))
    samples = []
    for i in range(env.n):
        state = None
        for obs, legal in frames:
            x, m = obs[i:i+1], legal[i:i+1]
            start = thread_time_ns()
            q, state = actor(x, m, state)
            decide(q, m, cut)
            samples.append((thread_time_ns()-start)/1e6)
    p50, p95 = np.percentile(samples[100:], [50, 95])
    return dict(cpu_mean_ms=float(np.mean(samples[100:])), cpu_p50_ms=p50, cpu_p95_ms=p95)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("task", choices=("workstation", "vigil"))
    parser.add_argument("--nightly", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    task = args.task
    sys.path.insert(0, str(args.nightly or Path(__file__).resolve().parents[1] / "rl-pilot"))
    import train_rl as core
    args.out.mkdir(parents=True, exist_ok=True)
    dest = args.out / (task + ("-nightly" if args.nightly else "") + ".json")
    rows = []
    for seed in core.FIT_SEEDS:
        if args.nightly:
            actor, weights, _ = fit_reference(core, task, "hybrid", seed)
            actors = {"nightly": actor}
            info = {}
        else:
            from topology_pilot import suite
            actors, weights, info = suite(core, task, seed)
        for name, actor in actors.items():
            cut = calibrate(core, actor) if task == "vigil" else None
            if hasattr(actor, "reset_counts"):
                actor.reset_counts()
            tests = [evaluate(core, task, actor, s, cut) for s in TEST]
            counts = actor.counts() if hasattr(actor, "counts") else {}
            rows.append(dict(task=task, seed=seed, arm=name, tests=tests, cutoff=cut,
                             fingerprint=core.fingerprint(weights), **counts,
                             training=info if name == "learned" else {},
                             **measure(core, task, actor, cut)))
        dest.write_text(json.dumps(rows, allow_nan=False)+"\n")
        print(task, seed, flush=True)


if __name__ == "__main__":
    main()
