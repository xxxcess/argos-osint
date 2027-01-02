"""Check pairings before aggregating. Confidence intervals resample fit seeds."""
import json
from pathlib import Path
import sys

import numpy as np

from compare import COHORTS

SEEDS = (31, 47, 59, 71, 89)


def summary(folder, task):
    grouped = {}
    cohorts = {}
    for variant in ("nightly", "pilot", "layered", "imitation", "no_graph"):
        rows = json.loads((folder / f"{variant}-{task}.json").read_text())
        arms = ["supervised_mlp", "supervised", "hybrid"] if variant in ("nightly", "pilot") else [variant]
        if [(r["seed"], r["arm"]) for r in rows] != [(s, a) for s in SEEDS for a in arms]:
            raise ValueError("unpaired fits")
        for row in rows:
            if (row["task"], row["variant"]) != (task, variant):
                raise ValueError("mislabeled run")
            tests = row["tests"]
            if tuple(t["seed"] for t in tests) != COHORTS:
                raise ValueError("wrong test seeds")
            for test in tests:
                if test["episodes"] != 1024 or cohorts.setdefault(test["seed"], test["cohort"]) != test["cohort"]:
                    raise ValueError("test population mismatch")
            fields = (["alert_recall", "false_alert_rate", "type_macro_f1", "delay_windows", "type_accuracy",
                       "file_recall", "network_recall"] if task == "vigil" else
                      ["precision", "recall", "f1", "cost", "false_verifications", "complete"])
            scores = {k: np.mean([t[k] for t in tests]) for k in fields + ["exact_session", "reward"]}
            scores.update({k: row[k] for k in ("p50_ms", "p95_ms", "parameters", "active_steps")})
            key = variant + "/" + row["arm"] if len(arms) > 1 else variant
            grouped.setdefault(key, []).append(scores)
    result = {}
    rng = np.random.default_rng(712)
    indices = rng.integers(0, len(SEEDS), size=(10000, len(SEEDS)))
    primary = "type_macro_f1" if task == "vigil" else "f1"
    for name, rows in grouped.items():
        values = {k: np.mean([r[k] for r in rows]) for k in rows[0]}
        diff = np.array([a[primary] - b[primary] for a, b in zip(grouped["layered"], rows, strict=True)])
        values.update(layered_delta=diff.mean(), layered_wins=int((diff > 0).sum()),
                      delta_interval=np.percentile(diff[indices].mean(1), [2.5, 97.5]).tolist())
        result[name] = values
    return result


if __name__ == "__main__":
    folder = Path(sys.argv[1])
    report = {task: summary(folder, task) for task in ("workstation", "vigil")}
    (folder / "summary.json").write_text(json.dumps(report, indent=2, allow_nan=False) + "\n")
