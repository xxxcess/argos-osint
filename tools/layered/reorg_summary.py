"""Paired five-fit estimates. Test panels remain fixed in the intervals."""
import argparse
import itertools
import json
from pathlib import Path

import numpy as np

from reorg_eval import PANELS

SEEDS = (31, 47, 59, 71, 89)
RESAMPLES = np.array(list(itertools.product(range(5), repeat=5)))


def compare(x, y):
    diff = x-y
    return dict(delta=diff.mean(), fits=diff.tolist(),
                interval=np.percentile(diff[RESAMPLES].mean(1), [2.5, 97.5]).tolist())


def summarize(out, task):
    rows = [r for suffix in ("", "-nightly")
            for r in json.loads((out/(task+suffix+".json")).read_text())]
    online = {r["seed"]: r for r in json.loads((out/"online.json").read_text()) if r["task"] == task}
    index = {(r["seed"], r["arm"]): r for r in rows}
    arms = ("nightly", "selective", "local", "dense", "hub", "repeated",
            "opening", "rescore", "reorganize")
    if len(index) != len(rows) or set(index) != set(itertools.product(SEEDS, arms)):
        raise ValueError("missing or duplicate arm")
    reference = rows[0]["tests"]
    scores, allocation, timing = {}, {}, {}
    metrics = (("alert_recall", "false_alert_rate", "type_macro_f1", "premature_alert_rate")
               if task == "vigil" else ("f1", "recall", "precision", "cost"))
    for arm in arms:
        runs = [index[s, arm] for s in SEEDS]
        for r in runs:
            if arm != "nightly" and r["fingerprint"] != index[r["seed"], "selective"]["fingerprint"]:
                raise ValueError("backbone drift")
            for t, u, seed in zip(r["tests"], reference, PANELS, strict=True):
                if (t["seed"], t["episodes"], t["cohort"]) != (seed, 1024, u["cohort"]):
                    raise ValueError("cohort mismatch")
        scores[arm] = {k: np.array([np.mean([t[k] for t in r["tests"]]) for r in runs])
                       for k in (*metrics, "exact_session", "reward")}
        for k in ("cpu_p50_ms", "cpu_p95_ms", "cpu_mean_ms"):
            scores[arm][k] = np.array([r[k] for r in runs])
        if arm in ("opening", "rescore", "reorganize"):
            counts = [r["counts"] for r in runs]
            for c in counts:
                if c["openings"] != 3072 or sum(c["routes"].values()) != c["openings"]+c["later"]:
                    raise ValueError("missing routing history")
            allocation[arm] = {k: sum(c[k] for c in counts) for k in counts[0] if k != "routes"}
            allocation[arm]["routes"] = {k: sum(c["routes"][k] for c in counts)
                                         for k in counts[0]["routes"]}
    for arm in online[SEEDS[0]]["timing"]:
        timing[arm] = {k: np.array([online[s]["timing"][arm][k] for s in SEEDS])
                       for k in ("cpu_p50_ms", "cpu_p95_ms", "cpu_mean_ms")}

    def estimate(values):
        return {a: {k: dict(mean=v.mean(), change=compare(values["reorganize"][k], v))
                    for k, v in summary.items()} for a, summary in values.items()}

    return dict(results=estimate(scores), routes=allocation, optimized=estimate(timing),
                contrasts=[index[s, "reorganize"]["training"]["contrasts"] for s in SEEDS])


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("out", type=Path)
    folder = p.parse_args().out
    data = {t: summarize(folder, t) for t in ("workstation", "vigil")}
    (folder/"summary.json").write_text(json.dumps(data, allow_nan=False, indent=2)+"\n")
