"""Paired, offline policy benchmark for the Workstation and Vigil pilot environments."""
import argparse
import inspect
import json
from pathlib import Path
import sys
from time import perf_counter

import numpy as np

PIN = "672dc55b019726ea8f7d7f5a6d91d09ce22404a3"
PILOT = "2bcc4113718da1cee98c077d45070d16846b46c3"
COHORTS = (181201, 181202, 181203)
CALIBRATION = 181101


def fit_reference(core, task, arm, seed):
    """Keep the policy instance from the unmodified reference training loop."""
    fitted = []
    original = core.Policy

    def capture(*args, **kwargs):
        model = original(*args, **kwargs)
        fitted.append(model)
        return model

    core.Policy = capture
    try:
        if task == "vigil":
            import vigil_patrol
            report = vigil_patrol.fit(arm, seed, 80, "patrol")
        else:
            report = core.train(task, arm, seed, 80)
    finally:
        core.Policy = original
    model, = fitted
    assert core.fingerprint(model.p) == report["fitted_weights_sha256"]
    masked = "mask" in inspect.signature(model.online).parameters

    def predict(x, mask, state):
        if state is None:
            state = np.zeros((len(x), core.WIDTH), dtype=np.float32)
        return model.online(x, state, mask) if masked else model.online(x, state)

    return predict, model.p, report["transitions" if task == "vigil" else "active_transitions"]


def decide(scores, mask, threshold=None):
    if not np.isfinite(scores[mask]).all() or not mask.any(1).all():
        raise ValueError("nonfinite score or empty legal set")
    legal = np.where(mask, scores, -np.inf)
    if threshold is None:
        return legal.argmax(1)
    margin = legal[:, 1:].max(1) - legal[:, 0]
    return np.where(margin > threshold, legal[:, 1:].argmax(1) + 1, 0)


def calibrate(core, predict):
    env = core.make("vigil", CALIBRATION, 4096, True)
    x, mask = env.reset()
    state, margins = None, []
    for _ in range(env.horizon):
        scores, state = predict(x, mask, state)
        margins.append(scores[:, 1:].max(1) - scores[:, 0])
        x, mask, *_ = env.step(np.zeros(env.n, dtype=np.int64))
    benign = np.max(margins, axis=0)[env.kind == 0]
    return float(np.quantile(benign, 0.95, method="higher"))


def evaluate(core, task, predict, seed, cut):
    env = core.make(task, seed, 1024, True)
    x, mask = env.reset()
    cohort = core.cohort_fingerprint(env)
    state = None
    for _ in range(env.horizon):
        scores, state = predict(x, mask, state)
        actions = decide(scores, mask, cut)
        x, mask, _, done, _ = env.step(actions)
    if not done.all():
        raise ValueError("unfinished sessions")
    result = env.metrics()
    if task == "vigil":
        correct = (env.alert_step >= env.onset) & (env.alert_kind == env.kind)
        result["exact_session"] = float((correct | ((env.kind == 0) & (env.alert_step < 0))).mean())
    else:
        result["exact_session"] = float(((env.truth == env.attempted).all(1)).mean())
    return dict(seed=seed, cohort=cohort, **result)


def latency(core, task, predict, cut):
    # Unit batch, single decision. Exclude generation, verification and logging.
    x, mask = core.make(task, 181001, 1, True).reset()
    samples = []
    state = None
    for i in range(550):
        if i % 5 == 0:
            state = None
        start = perf_counter()
        scores, state = predict(x, mask, state)
        decide(scores, mask, cut)
        samples.append((perf_counter() - start) * 1000)
    return dict(zip(("p50_ms", "p95_ms"), np.percentile(samples[50:], [50, 95]).tolist()))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("task", choices=["workstation", "vigil"])
    parser.add_argument("variant", choices=["nightly", "pilot", "layered", "imitation", "no_graph"])
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--nightly-dir", type=Path, default=Path(".agent-scratch/tools/rl-pilot"))
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    sys.path.insert(0, str(args.nightly_dir if args.variant == "nightly" else root / "rl-pilot"))
    import train_rl as core
    reference = args.variant in ("nightly", "pilot")
    arms = ("supervised_mlp", "supervised", "hybrid") if reference else (args.variant,)
    rows = []
    args.output.parent.mkdir(parents=True, exist_ok=True)
    for seed in core.FIT_SEEDS:
        for arm in arms:
            start = perf_counter()
            if reference:
                predict, weights, exposure = fit_reference(core, args.task, arm, seed)
            else:
                from policy import train
                predict, weights, exposure = train(core, args.task, arm, seed)
            elapsed = perf_counter() - start
            cut = calibrate(core, predict) if args.task == "vigil" else None
            tests = [evaluate(core, args.task, predict, s, cut) for s in COHORTS]
            rows.append(dict(task=args.task, variant=args.variant, seed=seed, arm=arm,
                             parameters=sum(v.size for v in weights.values()),
                             weights=core.fingerprint(weights), active_steps=exposure,
                             fit_wall_s=elapsed, cutoff=cut, tests=tests,
                             **latency(core, args.task, predict, cut)))
            print(args.task, seed, arm, round(elapsed, 2), flush=True)
            args.output.write_text(json.dumps(rows, allow_nan=False, indent=2) + "\n")


if __name__ == "__main__":
    main()
