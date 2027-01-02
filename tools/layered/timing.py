"""Warm CPU decision profiles. Refit seed 31 and reject any weight mismatch."""
import argparse
import json
from pathlib import Path
import sys
from time import thread_time_ns

import numpy as np

from compare import decide, fit_reference


def profile(predict, cut, observations):
    times = []
    for i, (x, mask) in enumerate(observations):
        if i % 5 == 0:
            state = None
        start = thread_time_ns()
        q, state = predict(x, mask, state)
        decide(q, mask, cut)
        if i >= 100:
            times.append((thread_time_ns() - start) / 1e6)
    return dict(zip(("p50_ms", "p95_ms"), np.percentile(times, [50, 95]).tolist()))


def run(core, task, variant, folder):
    arm = ("supervised" if task == "vigil" else "supervised_mlp") if variant != "layered" else variant
    rows = json.loads((folder / f"{variant}-{task}.json").read_text())
    row, = [r for r in rows if r["arm"] == arm and r["seed"] == 31]
    if variant == "layered":
        from policy import train
        predict, parameters, _ = train(core, task, arm, 31)
    else:
        predict, parameters, _ = fit_reference(core, task, arm, 31)
    if row["weights"] != core.fingerprint(parameters):
        raise ValueError("refit differs from evaluated model")
    env = core.make(task, 181001, 220, True)
    x, mask = env.reset()
    frames = []
    for _ in range(5):
        frames.append((x, mask))
        # Common deterministic trace. Wait in Vigil, first legal check in Studio.
        x, mask, *_ = env.step(mask.argmax(1))
    observations = [(x[i:i+1], m[i:i+1]) for i in range(env.n) for x, m in frames]
    extra = {}
    if variant == "layered":
        from compact import actor
        from compare import COHORTS, decide
        fast = actor(task, parameters)
        total, disagreements, max_error = 0, 0, 0.
        for s in COHORTS:
            env = core.make(task, s, 1024, True)
            x, mask = env.reset()
            a, b = None, None
            for _ in range(env.horizon):
                q, a = predict(x, mask, a)
                r, b = fast(x, mask, b)
                max_error = max(max_error, float(np.abs(q[mask] - r[mask]).max()))
                act = decide(q, mask, row["cutoff"])
                disagreements += int((act != decide(r, mask, row["cutoff"])).sum())
                total += int((~env.done).sum())
                x, mask, *_ = env.step(act)
        extra["compact"] = dict(active=total, disagreements=disagreements, max_error=max_error,
                                **profile(fast, row["cutoff"], observations))
    return dict(arm=arm, task=task, variant=variant, weights=row["weights"], seed=31, **extra,
                decisions=len(observations) - 100, **profile(predict, row["cutoff"], observations))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("variant", choices=["nightly", "pilot", "layered"])
    parser.add_argument("folder", type=Path)
    args = parser.parse_args()
    directory = Path(".agent-scratch/tools/rl-pilot") if args.variant == "nightly" else Path("tools/rl-pilot")
    sys.path.insert(0, str(directory))
    import train_rl
    result = [run(train_rl, t, args.variant, args.folder) for t in ("workstation", "vigil")]
    (args.folder / f"timing-{args.variant}.json").write_text(json.dumps(result, indent=2) + "\n")
