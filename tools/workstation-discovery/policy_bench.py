"""Paired evaluations of the controller, its ablations and the frozen scorer."""

import argparse
import csv
import json
import time
from pathlib import Path

import numpy as np
from threadpoolctl import threadpool_limits

from policy import ARMS, Controller
from readiness import qualified
from studio import SHA, Release, load_panel, metrics


def grade(decision, data):
    rows = []
    for i, r in enumerate(decision.decisions()):
        gold = data["truth"][i]
        choice = r["suggestion"]
        category = 1 if choice in gold else 2 if choice else 3 if gold else 0
        rows.append(
            dict(
                case=data["ids"][i],
                cohort=data["cohorts"][i],
                truth="|".join(sorted(gold)),
                category=category,
                **r,
            )
        )
    return rows


def dump(out, rows):
    with out.open("w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=list(rows[0]))
        writer.writeheader()
        writer.writerows(rows)


def run(out, repeats=15):
    out.mkdir(exist_ok=False, parents=True)
    results = []
    decisions = []
    timings = []
    traces = {}
    evidence = []
    for panel in ["complete", "sampled"]:
        model, train, test = load_panel(panel)
        assert not set(train["ids"]) & set(test["ids"])
        parity = Release(model).parity(model)
        print(panel, parity, flush=True)
        inputs = test["items"], test["groups"], len(test["ids"])
        if panel == "complete":
            for item, group in zip(test["items"], test["groups"], strict=True):
                if item["lens"] == "model_readiness":
                    counts = item.get("support")
                    evidence.append(
                        {
                            "case": test["ids"][group],
                            "support": json.dumps(counts),
                            "sufficient": qualified(counts),
                        }
                    )
            dump(out / "readiness.csv", evidence)
            print(
                "Fixture support preparation, held-out panel ms",
                test["support_preparation_ms"],
            )
        for seed in (42, 137, 941):
            controllers = {}
            fits = {}
            ref = {}
            times = {}
            saved = {}
            for arm in ARMS:
                start = time.perf_counter_ns()
                controllers[arm] = Controller(panel, model, train, arm, seed)
                fits[arm] = (time.perf_counter_ns() - start) / 1.0e6
                ref[arm] = controllers[arm].recommend(*inputs)
                times[arm] = []
                saved[arm] = []
                np.testing.assert_array_equal(ref["release"].primary, ref[arm].primary)
                if panel == "sampled":
                    assert not controllers[arm].experts
                    np.testing.assert_array_equal(
                        ref["release"].primary, ref[arm].recommendation
                    )
            np.testing.assert_array_equal(
                ref["selective"].recommendation, ref["eager"].recommendation
            )
            # Rotate the arms on each pass. Fit, labels, JSON serialization and parity checks are outside timings.
            for i in range(repeats):
                j = i % len(ARMS)
                for arm in ARMS[j:] + ARMS[:j]:
                    cpu = time.process_time_ns()
                    clock = time.perf_counter_ns()
                    result = controllers[arm].recommend(*inputs)
                    wall = (time.perf_counter_ns() - clock) / 1.0e6
                    cpu_ms = (time.process_time_ns() - cpu) / 1.0e6
                    np.testing.assert_array_equal(
                        result.recommendation, ref[arm].recommendation
                    )
                    times[arm].append((wall, cpu_ms))
                    saved[arm].append(result.trace)
                    timings.append(
                        {
                            "panel": panel,
                            "method": arm,
                            "seed": seed,
                            "repeat": i,
                            "wall_ms": wall,
                            "cpu_ms": cpu_ms,
                        }
                    )
            for arm in ARMS:
                rows = grade(ref[arm], test)
                timing = np.array(times[arm])
                med = timing[:, 0].argsort()[len(timing) // 2]
                info = {"panel": panel, "method": arm, "seed": seed}
                for cohort in (
                    ["all", "original", "extension"] if panel == "complete" else ["all"]
                ):
                    sub = (
                        rows
                        if cohort == "all"
                        else [r for r in rows if r["cohort"] == cohort]
                    )
                    results.append(
                        dict(
                            **info,
                            subset=cohort,
                            **metrics(sub),
                            review_leads=sum(v["review_only"] for v in sub),
                            withheld=sum(v["withheld"] for v in sub),
                            wall_ms=float(np.median(timing[:, 0]))
                            if cohort == "all"
                            else "",
                            cpu_ms=float(np.median(timing[:, 1]))
                            if cohort == "all"
                            else "",
                            wall_p95_ms=float(np.percentile(timing[:, 0], 95))
                            if cohort == "all"
                            else "",
                            setup_ms=fits[arm] if cohort == "all" else "",
                            support_preparation_ms=test["support_preparation_ms"]
                            if cohort == "all"
                            and arm not in ("release", "link_only", "previous")
                            else "",
                        )
                    )
                decisions.extend(dict(**info, **r) for r in rows)
                if seed == 42:
                    traces[panel + "-" + arm] = saved[arm][med]
                    print(
                        arm,
                        metrics(rows),
                        round(float(np.median(timing[:, 0])), 3),
                        flush=True,
                    )
    dump(out / "scores.csv", results)
    dump(out / "decisions.csv", decisions)
    dump(out / "timings.csv", timings)
    (out / "traces.json").write_text(
        json.dumps({"sha": SHA, "traces": traces}, indent=2, allow_nan=False) + "\n"
    )
    return results


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--repeats", type=int, default=15)
    args = p.parse_args()
    if args.repeats < 1:
        p.error("repeats must be positive")
    with threadpool_limits(limits=1):
        run(args.out, args.repeats)
