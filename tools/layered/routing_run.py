"""Refit incumbent and selective pilots on the same seeds. See routing.md."""
import argparse
import hashlib
import json
from pathlib import Path
import sys
from time import thread_time_ns

import numpy as np

from compare import COHORTS, calibrate, decide, evaluate, fit_reference

FRESH = (281201, 281202, 281203)
UNSEEN = (381201, 381202, 381203)
PANELS = {"original": COHORTS, "fresh": FRESH, "unseen": UNSEEN}
EXITS = {"vigil": ("light", "always", "selective"),
         "workstation": ("light", "always", "gain", "selective")}
REFERENCES = {"nightly": ("supervised_mlp", "supervised", "hybrid"),
              "pilot": ("supervised_mlp", "supervised", "hybrid"),
              "prior": ("layered", "imitation", "no_graph")}


def cost(core, task, predict, cutoff):
    """One CPU thread on a common input sequence, with 100 warm-up steps."""
    e = core.make(task, 192240, 220, True)
    x, mask = e.reset()
    frames = []
    for _ in range(5):
        frames.append((x, mask))
        x, mask, *_ = e.step(mask.argmax(1))
    samples = []
    for i in range(e.n):
        state = None
        for obs, legal in frames:
            x, mask = obs[i:i+1], legal[i:i+1]
            start = thread_time_ns()
            q, state = predict(x, mask, state)
            decide(q, mask, cutoff)
            samples.append((thread_time_ns() - start) / 1e6)
    return {"cpu_mean_ms": float(np.mean(samples[100:])),
            "cpu_p95_ms": float(np.percentile(samples[100:], 95))}


def score(core, task, name, seed, predict, parameters, info):
    cutoff = calibrate(core, predict) if task == "vigil" else None
    trials = {}
    for panel, seeds in PANELS.items():
        if hasattr(predict, "reset_counts"):
            predict.reset_counts()
        if task == "workstation" and name in EXITS[task]:
            actions = hashlib.sha256()

            def record(x, mask, state):
                q, h = predict(x, mask, state)
                actions.update(decide(q, mask).astype(np.uint8).tobytes())
                return q, h

            rows = [evaluate(core, task, record, s, cutoff) for s in seeds]
        else:
            rows = [evaluate(core, task, predict, s, cutoff) for s in seeds]
        trials[panel] = dict(tests=rows)
        if task == "workstation" and name in EXITS[task]:
            trials[panel]["action_digest"] = actions.hexdigest()
        if hasattr(predict, "reset_counts"):
            trials[panel].update(predict.counts())
    return dict(arm=name, task=task, seed=seed, parameters=sum(w.size for w in parameters.values()),
                fingerprint=core.fingerprint(parameters), cutoff=cutoff, trials=trials, info=info,
                **cost(core, task, predict, cutoff))


def run(core, task, variant, seed):
    if variant == "routing":
        from routing import fit, Routed
        weights, info = fit(core, task, seed)
        for mode in EXITS[task]:
            yield score(core, task, mode, seed, Routed(task, weights, mode), weights, info)
    else:
        for arm in REFERENCES[variant]:
            if variant == "prior":
                from policy import train
                from compact import actor
                predict, weights, _ = train(core, task, arm, seed)
                if arm == "layered":
                    predict = actor(task, weights)
            else:
                predict, weights, _ = fit_reference(core, task, arm, seed)
            yield score(core, task, variant + "/" + arm, seed, predict, weights, {})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("task", choices=["workstation", "vigil"])
    parser.add_argument("variant", choices=[*REFERENCES, "routing"])
    parser.add_argument("--out", type=Path, default=Path(".agent-scratch/select/pilots"))
    args = parser.parse_args()
    path = Path(".agent-scratch/tools/rl-pilot") if args.variant == "nightly" else Path(__file__).resolve().parents[1] / "rl-pilot"
    sys.path.insert(0, str(path))
    import train_rl as core
    args.out.mkdir(parents=True, exist_ok=True)
    rows = []
    for seed in core.FIT_SEEDS:
        rows.extend(run(core, args.task, args.variant, seed))
        print(args.task, args.variant, seed, flush=True)
        (args.out / f"{args.task}-{args.variant}.json").write_text(json.dumps(rows, allow_nan=False) + "\n")
