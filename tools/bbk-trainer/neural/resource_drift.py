"""Chronological drift check, offline only. Run with statsmodels==0.15.0.

First complete cycles (~20% of each series) are a fully observed, separately
charged historical reference. Only post-reference readings enter the sampling
budget. Windows are disjoint. Results measure sustained departures from that
reference, not externally annotated changes, forecast accuracy or incidents.
"""

import argparse
import csv
from importlib.util import find_spec
from pathlib import Path
from statistics import median, mean

from resource_policy import Memory

BUDGETS = (1, 5, 10, 25, 50, 75, 100)
PHASES = 32


def series():
    root = Path(find_spec("statsmodels").origin).parent / "datasets"

    def read(name):
        with (root / name / (name + ".csv")).open(newline="") as f:
            return list(csv.DictReader(f))

    # Name, observations in file chronology, seasonal period, scoring window.
    yield "Nile flow", [float(r["volume"]) for r in read("nile")], 1, 10
    yield "US unemployment", [float(r["unemp"]) for r in read("macrodata")], 1, 8
    yield "EU electrical turnover", [
        float(list(r.values())[1]) for r in read("elec_equip")
    ], 12, 12
    yield "Nino 1+2 SST", [
        float(v) for r in read("elnino") for v in list(r.values())[1:]
    ], 12, 12


def sustained(block):
    # Reference-only labels. Require a one-sigma median departure and
    # persistent same-side displacement across both halves.
    sign = 1 if median(block) >= 1 else -1 if median(block) <= -1 else 0
    mid = len(block) // 2
    return sign if min(sign * mean(block[:mid]), sign * mean(block[mid:])) >= 0.5 else 0


def detect(sample):
    memory = Memory()
    latest = 0
    for i, value in sample:
        memory.add(i, value)
        latest = value

    def alarm(score):
        return int(score >= 1) - int(score <= -1)

    # No readings -> no alarm. A singleton offers no variance estimate.
    if not memory.n:
        return 0, 0
    return alarm(latest), alarm(memory.mean)


def compare(name, values, season, width):
    prefix = (len(values) // (5 * season)) * season
    phase = [Memory() for _ in range(season)]
    for i in range(prefix):
        phase[i % season].add(i, values[i])
    baseline = Memory()
    for i in range(prefix):
        baseline.add(i, values[i] - phase[i % season].mean)
    if not baseline.std > 0:
        raise ValueError("insufficient reference variation")

    def z(i):
        return (values[i] - phase[i % season].mean) / baseline.std

    size = ((len(values) - prefix) // width) * width
    for pct in BUDGETS:
        budget = round(size * pct / 100)
        for offset in range(PHASES):
            # Exact global sample count independent of values. Fractional
            # phase shifts change placement without changing the budget.
            def selected(i):
                return (i * budget * PHASES + size * offset) // (size * PHASES)

            read = 0
            pred = []
            for start in range(0, size, width):
                ix = [
                    prefix + j
                    for j in range(start, start + width)
                    if selected(j + 1) > selected(j)
                ]
                read += len(ix)
                pred.append(detect((i, z(i)) for i in ix))
            assert read == budget
            # Evaluator reads all blocks only after freezing both arms.
            truth = [
                sustained([z(prefix + start + i) for i in range(width)])
                for start in range(0, size, width)
            ]
            for method, guesses in zip(("latest", "bounded"), zip(*pred)):
                hit = sum(t != 0 and t == g for t, g in zip(truth, guesses))
                false = sum(g != 0 and g != t for t, g in zip(truth, guesses))
                missed = sum(t != 0 and g != t for t, g in zip(truth, guesses))
                yield dict(
                    series=name,
                    pct=pct,
                    offset=offset,
                    arm=method,
                    reference=prefix,
                    monitored=size,
                    omitted_tail=len(values) - prefix - size,
                    reads=read,
                    windows=len(truth),
                    width=width,
                    positives=hit + missed,
                    hits=hit,
                    false_alarms=false,
                    missed=missed,
                )


def main(out):
    rows = [row for args in series() for row in compare(*args)]
    with out.open("w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=list(rows[0]))
        writer.writeheader()
        writer.writerows(rows)
    print("budget,arm,recall,precision,f1,false_alarms_per_replay")
    for pct in BUDGETS:
        for arm in ("latest", "bounded"):
            part = [r for r in rows if r["pct"] == pct and r["arm"] == arm]
            h, fp, fn = [
                sum(r[k] for r in part) for k in ("hits", "false_alarms", "missed")
            ]
            print(
                pct,
                arm,
                round(h / max(1, h + fn), 4),
                round(h / max(1, h + fp), 4),
                round(2 * h / max(1, 2 * h + fp + fn), 4),
                fp / PHASES,
                sep=",",
            )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=Path("drift.csv"))
    main(parser.parse_args().out)
