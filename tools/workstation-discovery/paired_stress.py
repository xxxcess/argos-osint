"""Independent paired trials for Workstation's local row discovery API.

Use Python 3.12 with the experiment's package versions. See PROTOCOL.md.
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import itertools
import json
import os
import platform
import subprocess
import sys
import time
from pathlib import Path

for setting in (
    "OPENBLAS_NUM_THREADS",
    "NUMEXPR_NUM_THREADS",
    "OMP_NUM_THREADS",
    "MKL_NUM_THREADS",
    "BLIS_NUM_THREADS",
    "NUMBA_NUM_THREADS",
    "VECLIB_MAXIMUM_THREADS",
):
    os.environ[setting] = "1"

import numpy as np
from sklearn.metrics import average_precision_score

ROOT_SEED = 1912436467955513247
SPLIT = 600
SHAPE = (2 * SPLIT, 8)
NULLS = (
    "gaussian",
    "student_t4",
    "lognormal",
    "gamma",
    "exponential",
    "rounded_lognormal",
)
ARMS = ("previous", "revised")


def plan():
    stream = np.random.default_rng(ROOT_SEED)
    cases = (
        list(
            itertools.product(
                ("clean", "nuisance"), (2.0, 3.0, 4.5), ("scattered", "bursts"), (-1, 1)
            )
        )
        * 12
    )
    cases += list(itertools.product(NULLS, (0.0,), ("none",), (0,))) * 120
    cases += (
        list(itertools.product(("benign_mode",), (4.5,), ("bursts",), (-1, 1))) * 12
    )
    for i in stream.permutation(len(cases)):
        case, sigma, pattern, sign = cases[i]
        yield {
            "case": case,
            "sigma": sigma,
            "pattern": pattern,
            "sign": sign,
            "data_seed": int(stream.integers(2**31)),
            "algorithm_seed": int(stream.integers(2**31)),
        }


def fixture(spec):
    rng = np.random.default_rng(spec["data_seed"])
    case = spec["case"]
    target = -1
    events = np.zeros(2 * SPLIT, bool)
    if case in ("clean", "nuisance", "benign_mode", "gaussian"):
        x = rng.normal(size=SHAPE)
    elif case == "student_t4":
        x = rng.standard_t(4, size=SHAPE)
    elif case in ("lognormal", "rounded_lognormal"):
        x = rng.lognormal(sigma=rng.uniform(0.65, 1.35, SHAPE[1]), size=SHAPE)
        if case == "rounded_lognormal":
            x = x.round(1)
    elif case == "gamma":
        x = rng.gamma(rng.uniform(0.45, 3, SHAPE[1]), size=SHAPE)
    elif case == "exponential":
        x = rng.exponential(size=SHAPE)
    else:
        raise ValueError(case)
    if case in NULLS:
        x *= rng.choice([-1, 1], SHAPE[1])
    else:
        cols = rng.permutation(SHAPE[1])
        target = int(cols[0])
        if case == "nuisance":
            x[:, cols[1:4]] = rng.lognormal(
                sigma=rng.uniform(0.65, 1.35, 3), size=(2 * SPLIT, 3)
            ) * rng.choice([-1, 1], 3)
        for start in range(0, 2 * SPLIT, 200):
            if spec["pattern"] == "bursts":
                i = start + int(rng.integers(185))
                events[i : i + 16] = True
            else:
                events[start + rng.choice(200, 16, replace=False)] = True
        x[events, target] += spec["sigma"] * spec["sign"]
        if case == "benign_mode":
            events[:] = False
    # Distinct units and zero references, constant throughout each table.
    x = x * rng.uniform(0.1, 6, SHAPE[1]) + rng.uniform(-100, 100, SHAPE[1])
    return x, events[SPLIT:], target


def write(file, rows):
    with file.open("w", newline="", encoding="utf-8") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0]))
        w.writeheader()
        w.writerows(rows)


def assess(y, flags, scores):
    assert (
        flags.dtype == bool
        and y.shape == scores.shape == flags.shape
        and np.isfinite(scores).all()
    )
    tp = int(np.sum(flags & y))
    fp = int(np.sum(flags & ~y))
    # At most 0.5% of normal held-out records may be incorrectly selected.
    # Reject all ties at the first score that would breach this ceiling.
    budget = int((~y).sum()) // 200
    cut = np.sort(scores[~y])[-budget - 1]
    ranked = scores > cut
    assert (ranked & ~y).sum() <= budget
    return {
        "held_out": len(y),
        "positives": int(y.sum()),
        "tp": tp,
        "fp": fp,
        "any_alert": int(flags.any()),
        "flags": int(flags.sum()),
        "ap": float(average_precision_score(y, scores)) if y.any() else None,
        "budget_tp": int((ranked & y).sum()) if y.any() else None,
        "budget_fp": int((ranked & ~y).sum()) if y.any() else None,
    }


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def run(source, path, arm):
    sys.path.insert(0, str(source.resolve()))
    import explore

    assert Path(explore.__file__).resolve() == source.resolve() / "explore.py"
    rows = []
    warm = np.random.default_rng(34933).normal(size=SHAPE)
    explore.discover(warm[:SPLIT], warm[SPLIT:], seed=42)
    for spec in plan():
        x, y, target = fixture(spec)
        checksum = hashlib.sha256(x.astype("<f8").tobytes() + y.tobytes()).hexdigest()
        x.flags.writeable = False
        start = time.perf_counter_ns()
        cpu = time.process_time_ns()
        result = explore.discover(x[:SPLIT], x[SPLIT:], seed=spec["algorithm_seed"])
        cpu = (time.process_time_ns() - cpu) / 1e6
        wall = (time.perf_counter_ns() - start) / 1e6
        rows.append(
            {
                "arm": arm,
                **spec,
                "target": target,
                "digest": checksum,
                **assess(y, result["flags"], result["scores"]),
                "route": result["report"]["route"],
                "wall_ms": round(wall, 5),
                "cpu_ms": round(cpu, 5),
            }
        )
    write(path / f"{arm}.csv", rows)
    print(
        arm,
        len(rows),
        round(sum(r["wall_ms"] for r in rows) / 1e3, 2),
        "seconds",
        flush=True,
    )


def subsets(rows):
    for group in ("clean", "nuisance"):
        yield group, [r for r in rows if r["case"] == group]
        for sig in (2.0, 3.0, 4.5):
            yield (
                f"{group}_{sig:g}sigma",
                [r for r in rows if r["case"] == group and float(r["sigma"]) == sig],
            )
    shifts = [r for r in rows if r["case"] in ("clean", "nuisance")]
    yield "all_shifts", shifts
    for pattern in ("bursts", "scattered"):
        yield pattern, [r for r in shifts if r["pattern"] == pattern]
    for sign in (-1, 1):
        yield (
            ("negative" if sign < 0 else "positive"),
            [r for r in shifts if int(r["sign"]) == sign],
        )
    for group in (*NULLS, "benign_mode"):
        yield group, [r for r in rows if r["case"] == group]
    yield "skew_only", [r for r in rows if r["case"] in NULLS[2:]]
    yield "symmetric_only", [r for r in rows if r["case"] in NULLS[:2]]
    yield "all_nulls", [r for r in rows if r["case"] in NULLS]


def summarize(g, rows):
    def total(k):
        return sum(int(r[k]) for r in rows)

    def quantile(k, q):
        return round(float(np.percentile([float(r[k]) for r in rows], q)), 5)

    pos = total("positives")
    hits = total("tp")
    alarms = total("fp")
    return {
        "group": g,
        "arm": rows[0]["arm"],
        "tables": len(rows),
        "alert_tables": total("any_alert"),
        "records": total("held_out"),
        "positives": pos,
        "tp": hits,
        "fp": alarms,
        "precision": hits / (hits + alarms) if pos and hits + alarms else None,
        "recall": hits / pos if pos else None,
        "fpr": alarms / (total("held_out") - pos),
        "mean_ap": np.mean([float(r["ap"]) for r in rows]) if pos else None,
        "recall_at_fpr005": total("budget_tp") / pos if pos else None,
        "budget_fp": total("budget_fp") if pos else None,
        "wall_median_ms": quantile("wall_ms", 50),
        "wall_p95_ms": quantile("wall_ms", 95),
        "cpu_median_ms": quantile("cpu_ms", 50),
        "cpu_p95_ms": quantile("cpu_ms", 95),
    }


def compare(path):
    data = []
    for arm in ARMS:
        with (path / f"{arm}.csv").open() as f:
            data.append(list(csv.DictReader(f)))
    assert len({r["data_seed"] for r in data[0]}) == len(data[0]) == 1032
    assert len({r["digest"] for r in data[0]}) == len(data[0])
    for a, b in zip(*data, strict=True):
        assert all(
            a[k] == b[k]
            for k in (
                "algorithm_seed",
                "data_seed",
                "case",
                "digest",
                "target",
                "positives",
            )
        )
    summary = []
    for (g, first), (other, second) in zip(*(subsets(d) for d in data), strict=True):
        assert g == other
        summary.extend([summarize(g, first), summarize(g, second)])
    write(path / "summary.csv", summary)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--previous", type=Path, required=True)
    parser.add_argument("--revised", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--worker", choices=ARMS, help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.worker:
        run(getattr(args, args.worker), args.out, args.worker)
        return
    args.out.mkdir(parents=True, exist_ok=False)
    meta = {
        "python": platform.python_version(),
        "platform": platform.machine(),
        "generator": digest(Path(__file__)),
        "trials": len(list(plan())),
    }
    for arm in ARMS:
        src = getattr(args, arm)
        meta[arm] = {p.name: digest(p) for p in src.glob("*.py")}
        subprocess.run([sys.executable, "-B", *sys.argv, "--worker", arm], check=True)
    compare(args.out)
    (args.out / "metadata.json").write_text(json.dumps(meta, indent=2) + "\n")


if __name__ == "__main__":
    main()
