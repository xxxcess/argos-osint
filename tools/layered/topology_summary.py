"""Check cohort and weight identity, then pair the five pilot fits against selective."""
import argparse
import itertools
import json
from pathlib import Path

import numpy as np

from topology_eval import TEST

SEEDS = (31, 47, 59, 71, 89)
SAMPLES = np.array(list(itertools.product(range(len(SEEDS)), repeat=len(SEEDS))))


def summarize(folder, task):
    files = [task, task+"-nightly", *(f"bank-{s}" for s in SEEDS)]
    rows = [r for f in files for r in json.loads((folder/(f+".json")).read_text())
            if r["task"] == task]
    index = {(r["arm"], r["seed"]): r for r in rows}
    arms = sorted({r["arm"] for r in rows})
    if len(rows) != len(index) or len(index) != 15*len(SEEDS) or len(arms) != 15:
        raise ValueError("incorrect pilot schedule")
    keys = ("precision", "recall", "f1") if task == "workstation" else (
        "alert_recall", "false_alert_rate", "type_macro_f1")
    values = {}
    for arm in arms:
        runs = [index[arm, s] for s in SEEDS]
        for r in runs:
            if arm != "nightly" and r["fingerprint"] != index["selective", r["seed"]]["fingerprint"]:
                raise ValueError("different backbone")
            for t, a, seed in zip(r["tests"], index["selective", SEEDS[0]]["tests"], TEST, strict=True):
                if (t["seed"], t["episodes"], t["cohort"]) != (seed, 1024, a["cohort"]):
                    raise ValueError("different population")
        scores = {k: np.array([np.mean([t[k] for t in r["tests"]]) for r in runs])
                  for k in (*keys, "exact_session")}
        scores.update({k: np.array([r[k] for r in runs]) for k in ("cpu_p50_ms", "cpu_p95_ms")})
        values[arm] = scores
    result = {}
    for arm, metrics in values.items():
        result[arm] = {}
        for k, scores in metrics.items():
            delta = scores-values["selective"][k]
            low, high = np.percentile(delta[SAMPLES].mean(1), (2.5, 97.5))
            result[arm][k] = dict(mean=scores.mean(), delta=delta.mean(),
                                  paired_95=[low, high], seed_deltas=delta.tolist())
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    folder = parser.parse_args().out
    results = {t: summarize(folder, t) for t in ("workstation", "vigil")}
    (folder/"paired.json").write_text(json.dumps(results, allow_nan=False, indent=2)+"\n")
