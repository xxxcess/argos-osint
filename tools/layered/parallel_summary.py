"""Validate paired pilot populations and summarize fixed-panel, fit-seed variation."""
import argparse
import itertools
import json
from pathlib import Path

import numpy as np

from parallel_pilot import ARMS, PANEL


def summarize(root, task):
    rows = json.loads((root / (task + ".json")).read_text())
    rows += json.loads((root / (task + "-nightly.json")).read_text())
    arms = ("nightly_hybrid", *ARMS)
    seeds = sorted({r["seed"] for r in rows})
    index = {(r["arm"], r["seed"]): r for r in rows}
    if (len(seeds) != 5 or len(index) != len(rows)
            or set(index) != set(itertools.product(arms, seeds))):
        raise ValueError("incomplete or duplicate paired fits")
    cohorts = {}
    for r in rows:
        if r["task"] != task or tuple(t["seed"] for t in r["tests"]) != PANEL:
            raise ValueError("unexpected panel")
        if r["arm"] in ARMS and r["fingerprint"] != index["selective", r["seed"]]["fingerprint"]:
            raise ValueError("routed weights changed")
        for t in r["tests"]:
            if t["episodes"] != 1024 or cohorts.setdefault(t["seed"], t["cohort"]) != t["cohort"]:
                raise ValueError("unpaired test population")
    metrics = (("f1", "precision", "recall", "exact_session", "reward")
               if task == "workstation" else
               ("alert_recall", "false_alert_rate", "type_macro_f1", "exact_session", "reward"))
    # Enumerate the empirical bootstrap for five paired fits, holding the cases fixed.
    samples = np.array(list(itertools.product(range(5), repeat=5)))
    report = {}
    for arm in arms:
        def series(name, metric):
            return np.array([np.mean([t[metric] for t in index[name, s]["tests"]])
                             for s in seeds])
        stats = {}
        for metric in metrics:
            values = series(arm, metric)
            delta = values - series("selective", metric)
            stats[metric] = dict(mean=float(values.mean()), delta=float(delta.mean()),
                                 paired95=np.quantile(delta[samples].mean(1), [.025, .975]).tolist())
        stats["mean_of_cpu_p95_ms"] = float(np.mean([index[arm, s]["cpu_p95_ms"] for s in seeds]))
        report[arm] = stats
    return dict(cohorts=cohorts, seeds=seeds, reference="selective", arms=report)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    args = parser.parse_args()
    print(json.dumps({task: summarize(args.root, task) for task in ("workstation", "vigil")},
                     indent=2, allow_nan=False))
