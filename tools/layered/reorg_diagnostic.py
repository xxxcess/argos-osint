"""Post hoc episode-level impact of selective changes. Never used for fitting."""
import argparse
from collections import defaultdict
import gzip
import json
from pathlib import Path

import numpy as np


def inspect(folder):
    with gzip.open(folder/"episodes.jsonl.gz", "rt") as f:
        rows = [json.loads(line) for line in f]
    if len(rows) != 1440 or len({r["scenario"] for r in rows}) != len(rows):
        raise ValueError("incomplete lab panel")
    groups = defaultdict(list)
    for r in rows:
        d = r["panel"].split("_")[0]
        arms = r["arms"]
        trial, opening = arms["reorganize"], arms["opening"]
        first = next((i for i, s in enumerate(trial["steps"]) if s["changed"]), None)
        if trial["receipts"][:first] != opening["receipts"][:first]:
            raise ValueError("actions diverged before first switch")
        delta = trial["utility"]-opening["utility"]
        sensitivity = np.ptp([arms[k]["utility"] for k in ("parallel", "nearest", "disconnected")])
        obs = dict(utility=delta, differing_fixed=sensitivity > 1e-8,
                   action_changed=trial["receipts"] != opening["receipts"],
                   better=delta > 1e-8, worse=delta < -1e-8)
        groups[d].append((r["seed"], r["panel"], obs))
        if first is None:
            groups[d+"_held"].append(obs)
        else:
            event = trial["steps"][first]
            groups[d+"_switched"].append(obs)
            groups[d+"_"+event["reason"]].append(obs)
    summary = {}
    rng = np.random.default_rng(82731)
    for k, group in groups.items():
        if k in ("infil", "kingdoms"):
            by_panel = defaultdict(list)
            for seed, panel, row in group:
                by_panel[seed, panel].append(row["utility"])
            means = [rng.choice(v, size=(4000, len(v))).mean(1) for v in by_panel.values()]
            summary[k] = dict(interval=np.percentile(np.mean(means, axis=0), [2.5, 97.5]).tolist())
        else:
            summary[k] = dict(episodes=len(group), utility_delta=np.mean([r["utility"] for r in group]),
                              **{m: int(sum(r[m] for r in group))
                                 for m in ("action_changed", "differing_fixed", "better", "worse")})
    return summary


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    root = parser.parse_args().folder
    (root/"impact.json").write_text(json.dumps(inspect(root), indent=2, allow_nan=False)+"\n")
