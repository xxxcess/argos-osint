"""Pair every arm and verify common populations before comparing routed exits."""
import argparse
import json
from pathlib import Path

import numpy as np

from routing_run import EXITS, PANELS, REFERENCES

SEEDS = (31, 47, 59, 71, 89)


def load_rows(folder, task):
    cohorts, weights, fits = {}, {}, {}
    for variant, names in {**REFERENCES, "routing": EXITS[task]}.items():
        rows = json.loads((folder / f"{task}-{variant}.json").read_text())
        arms = names if variant == "routing" else [variant + "/" + name for name in names]
        if [(row["seed"], row["arm"]) for row in rows] != [(s, a) for s in SEEDS for a in arms]:
            raise ValueError("missing fit or wrong arm order")
        for row in rows:
            if row["task"] != task:
                raise ValueError("mislabeled domain")
            if variant == "routing":
                if weights.setdefault(row["seed"], row["fingerprint"]) != row["fingerprint"]:
                    raise ValueError("exits must share one frozen policy")
            for panel, seeds in PANELS.items():
                trial = row["trials"][panel]
                if tuple(test["seed"] for test in trial["tests"]) != seeds:
                    raise ValueError("incorrect cohort seed")
                for test in trial["tests"]:
                    if test["episodes"] != 1024 or cohorts.setdefault(test["seed"], test["cohort"]) != test["cohort"]:
                        raise ValueError("mismatched test population")
                if variant == "routing":
                    total, used = trial["active_steps"], trial["graph_steps"]
                    if (not 3072 <= total <= 3072 * (6 if task == "workstation" else 20)
                            or not 0 <= used <= total
                            or (row["arm"] == "light" and used)
                            or (row["arm"] == "always" and used != total)):
                        raise ValueError("invalid active row accounting")
            fits.setdefault(row["arm"], []).append(row)
    if len(set(cohorts.values())) != len(cohorts):
        raise ValueError("repeated test cohort")
    return fits


def summary(folder, task):
    fits = load_rows(folder, task)
    fields = (["alert_recall", "false_alert_rate", "type_macro_f1", "delay_windows",
               "type_accuracy", "file_recall", "network_recall", "premature_alert_rate"]
              if task == "vigil" else
              ["precision", "recall", "f1", "cost", "false_verifications", "complete", "operations"])
    primary = fields[2]
    indices = np.random.default_rng(1722).integers(0, len(SEEDS), (10000, len(SEEDS)))
    result = {}
    for panel in PANELS:
        def values(arm, field):
            return np.array([np.mean([t[field] for t in row["trials"][panel]["tests"]])
                             for row in fits[arm]])
        result[panel] = {}
        for arm, rows in fits.items():
            report = {key: values(arm, key).mean() for key in fields + ["exact_session", "reward"]}
            report.update({key: np.mean([row[key] for row in rows]) for key in
                           ("cpu_mean_ms", "cpu_p95_ms", "parameters")})
            delta = values("selective", primary) - values(arm, primary)
            report.update(paired_delta=delta.mean(), selective_wins=int((delta > 0).sum()),
                          delta_interval=np.percentile(delta[indices].mean(1), [2.5, 97.5]).tolist())
            if arm in EXITS[task]:
                for key in ("active_steps", "graph_steps"):
                    report[key] = sum(r["trials"][panel][key] for r in rows)
                report["activation_rate"] = report["graph_steps"] / report["active_steps"]
                if task == "workstation":
                    report["matching_full_action_panels"] = sum(
                        row["trials"][panel]["action_digest"] == full["trials"][panel]["action_digest"]
                        for row, full in zip(rows, fits["always"]))
            result[panel][arm] = report
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, nargs="?", default=Path(".agent-scratch/select/pilots"))
    folder = parser.parse_args().folder
    report = {task: summary(folder, task) for task in ("workstation", "vigil")}
    (folder / "summary.json").write_text(json.dumps(report, indent=2, allow_nan=False) + "\n")
