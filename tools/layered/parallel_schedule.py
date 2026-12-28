"""Verify concurrent branches and measure end-to-end scheduling overhead."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import sys
from time import perf_counter_ns

import numpy as np

from compare import decide, evaluate
from parallel_pilot import Parallel, PANEL, fit


def benchmark(core, task, actors, cutoff, batch):
    env = core.make(task, 192240, batch, True)
    x, mask = env.reset()
    states = [None, None]
    samples = [[], []]
    n = 250 if batch == 1 else 60
    step = 0
    for j in range(n + 30):
        if step == env.horizon or env.done.all():
            env = core.make(task, 192241 + j, batch, True)
            x, mask = env.reset()
            states = [None, None]
            step = 0
        decisions = {}
        for k in (j % 2, 1 - j % 2):
            start = perf_counter_ns()
            scores, states[k] = actors[k](x, mask, states[k])
            actions = decide(scores, mask, cutoff)
            elapsed = (perf_counter_ns() - start) / 1e6
            if j >= 30:
                samples[k].append(elapsed)
            decisions[k] = scores, actions
        np.testing.assert_array_equal(decisions[0][0], decisions[1][0])
        np.testing.assert_array_equal(decisions[0][1], decisions[1][1])
        np.testing.assert_array_equal(states[0], states[1])
        x, mask, *_ = env.step(decisions[0][1])
        step += 1
    return {name: dict(n=n, median_ms=float(np.median(v)), p95_ms=float(np.percentile(v, 95)))
            for name, v in zip(("serial", "concurrent"), samples, strict=True)}


def run(core, root, task, pool):
    reports = []
    for row in json.loads((root / (task + ".json")).read_text()):
        if row["arm"] != "parallel":
            continue
        weights, _ = fit(core, task, row["seed"])
        if core.fingerprint(weights) != row["fingerprint"]:
            raise ValueError("changed weights")
        concurrent = Parallel(task, weights, "parallel", executor=pool)
        cut = row["cutoff"]
        tests = [evaluate(core, task, concurrent, s, cut) for s in PANEL]
        if tests != row["tests"]:
            raise ValueError("schedule changed test scores")
        actors = (Parallel(task, weights, "parallel"), concurrent)
        timing = {str(b): benchmark(core, task, actors, cut, b) for b in (1, 1024)}
        reports.append(dict(seed=row["seed"], fingerprint=row["fingerprint"],
                            identical_panel_scores=True, wall=timing))
    if len(reports) != 5:
        raise ValueError("expected five paired fits")
    return reports


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("task", choices=("workstation", "vigil"))
    args = parser.parse_args()
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "rl-pilot"))
    import train_rl as core
    with ThreadPoolExecutor(max_workers=1) as worker:
        print(json.dumps(run(core, args.root, args.task, worker), indent=2, allow_nan=False))
