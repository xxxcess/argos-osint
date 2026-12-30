"""Run the selective numeric controller benchmark, stress checks, and CSV smoke tests."""

import csv
import json
import tempfile
import time
import unittest
from pathlib import Path

import numpy as np
from sklearn.metrics import average_precision_score

from explore import THRESHOLD, _direction, _residuals, _validate, analyze, discover
from row_test import delivery, fit_view, predict, sensor

OUT = Path(__file__).resolve().parent / "discovery"
SEEDS = tuple(range(57001, 57006))
CASES = {
    "delivery": ["planned", "actual", "distance", "packages", "weight", "volume"],
    "sensor": [f"sensor{i + 1}" for i in range(8)],
    "curve": ["a", "load", "b", "c", "response", "d", "e", "f"],
    "null": [f"channel{i + 1}" for i in range(8)],
}


def fixture(case, seed):
    if case == "delivery":
        return delivery(seed)
    if case == "sensor":
        return sensor(seed)
    rng = np.random.default_rng(seed + 20000)
    x = rng.normal(size=(1200, 8))
    if case == "null":
        return x, np.zeros(len(x), bool)
    x[:, 1] = rng.uniform(-1, 1, len(x))
    shifted = rng.random(len(x)) < 0.08
    x[:, 4] = 4 * x[:, 1] ** 2 + 1.3 * shifted + 0.10 * x[:, 4]
    return x, shifted


def top_decile(scores):
    flags = np.zeros(len(scores), bool)
    flags[np.argsort(-scores, kind="stable")[: len(scores) // 10]] = True
    return flags


def raw_reference(seed, train, test):
    v = fit_view("raw", seed, train, test)
    return {
        "scores": v["scores"],
        "flags": top_decile(v["scores"]),
        "coords": v["coords"],
        "route": "raw",
    }


def gated_reference(train, test):
    """Matched abstention and signed score using original fields alone."""
    n_train = len(train)
    n = n_train - n_train // 3
    x = np.vstack((train, test))
    z = (x - x[:n].mean(axis=0)) / np.maximum(x[:n].std(axis=0), 1e-9)
    candidates = []
    for i in range(z.shape[1]):
        info, signed = _direction(z[:, i], n, "raw", {"field": i})
        if info["eligible"]:
            candidates.append((info, signed, z[:, :3]))
    chosen = max(candidates, key=lambda c: c[0]["strength"]) if candidates else None
    accepted = chosen is not None and _validate(chosen, n, n_train)[0]
    if accepted:
        scores = chosen[1][n_train:]
        flags = scores > THRESHOLD
    else:
        scores = np.abs(_residuals(z[:n], z[n_train:])[0]).max(axis=1)
        flags = np.zeros(len(test), bool)
    return {
        "scores": scores,
        "flags": flags,
        "coords": z[n_train:, :3],
        "route": "raw",
        "accepted": accepted,
    }


def score(case, seed, method, v, wall, cpu, y):
    flags = v["flags"]
    rank = top_decile(v["scores"])
    tp = int((flags & y).sum())
    return {
        "case": case,
        "seed": seed,
        "method": method,
        "route": v["route"],
        "accepted": v.get("accepted", ""),
        "held_out": len(y),
        "positives": int(y.sum()),
        "flags": int(flags.sum()),
        "tp": tp,
        "fp": int(flags.sum()) - tp,
        "fn": int(y.sum()) - tp,
        "average_precision": min(1.0, float(average_precision_score(y, v["scores"])))
        if y.any()
        else None,
        "recall_at_10pct": float(rank[y].mean()) if y.any() else None,
        "issued_precision": tp / int(flags.sum()) if flags.any() else None,
        "issued_recall": tp / int(y.sum()) if y.any() else None,
        "false_positive_rate": float(flags[~y].mean()),
        "wall_ms": wall,
        "cpu_ms": cpu,
    }


def trial(case, seed, examples, points):
    x, truth = fixture(case, seed)
    train, test = np.split(x, 2)
    methods = {
        "raw": lambda: raw_reference(seed, train, test),
        "exhaustive": lambda: predict(seed, train, test)["adaptive"],
        "raw_gate": lambda: gated_reference(train, test),
        "previous": lambda: discover(train, test, CASES[case], seed, legacy=True),
        "selective": lambda: discover(train, test, CASES[case], seed),
    }
    measured = {}
    for name in np.random.default_rng(seed).permutation(list(methods)).tolist():
        wall, cpu = time.perf_counter(), time.process_time()
        view = methods[name]()
        wall, cpu = (
            1000 * (time.perf_counter() - wall),
            1000 * (time.process_time() - cpu),
        )
        if name in {"previous", "selective"}:
            for k in ("route", "accepted"):
                view[k] = view["report"][k]
            assert view["neighborhood"] is None
        measured[name] = (view, wall, cpu)
    y = truth[len(train) :]
    rows = []
    for name in methods:
        v, wall, cpu = measured[name]
        rows.append(score(case, seed, name, v, wall, cpu, y))
        if seed == SEEDS[0]:
            if name == "selective":
                examples[case] = v["report"]
            flags = v["flags"]
            codes = np.select([flags & y, flags, y], [1, 2, 3], 0)
            xyz = np.zeros((len(y), 3))
            xyz[:, : min(3, v["coords"].shape[1])] = v["coords"][:, :3]
            points.setdefault(case, {})[name] = [
                [*p, int(c), f"{case} {i + len(train) + 1}"]
                for i, (p, c) in enumerate(zip(xyz.round(5).tolist(), codes))
            ]
    return rows, measured["selective"][0]["report"]


def aggregate(rows):
    summary = []
    for case, method in dict.fromkeys((r["case"], r["method"]) for r in rows):
        runs = [r for r in rows if (r["case"], r["method"]) == (case, method)]
        row = {
            "case": case,
            "method": method,
            "runs": len(runs),
            "accepted": sum(r["accepted"] is True for r in runs)
            if runs[0]["accepted"] != ""
            else "",
        }
        for k in ("held_out", "positives", "flags", "tp", "fp", "fn"):
            row[k] = sum(r[k] for r in runs)
        for k in ("average_precision", "recall_at_10pct"):
            values = [r[k] for r in runs if r[k] is not None]
            row[k + "_mean"] = np.mean(values) if values else None
            row[k + "_sd"] = np.std(values, ddof=1) if len(values) > 1 else None
        row["issued_precision"] = row["tp"] / row["flags"] if row["flags"] else None
        row["issued_recall"] = (
            row["tp"] / row["positives"] if row["positives"] else None
        )
        row["false_positive_rate"] = row["fp"] / (row["held_out"] - row["positives"])
        for k in ("wall_ms", "cpu_ms"):
            row[k + "_median"] = np.median([r[k] for r in runs])
        summary.append(row)
    return summary


def null_stress():
    for index, name in enumerate(("normal", "student_t4", "lognormal")):
        for seed in range(61001 + index * 100, 61101 + index * 100):
            rng = np.random.default_rng(seed)
            size = (1200, 8)
            if name == "normal":
                x = rng.normal(size=size)
            elif name == "student_t4":
                x = rng.standard_t(4, size=size)
            else:
                x = rng.lognormal(size=size)
            old = discover(x[:600], x[600:], seed=seed, legacy=True)["report"]
            v = discover(x[:600], x[600:], seed=seed)
            r = v["report"]
            yield {
                "distribution": name,
                "seed": seed,
                "held_out": 600,
                "accepted": r["accepted"],
                "false_alarms": r["flagged"],
                "previous_false_alarms": old["flagged"],
                "previous_accepted": old["accepted"],
                "route": r["route"],
                "wall_ms": r["elapsed_ms"],
            }


def write_csv(name, rows):
    with (OUT / name).open("w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=list(rows[0]))
        writer.writeheader()
        writer.writerows(rows)


class CheckDiscovery(unittest.TestCase):
    def test_no_test_set_routing(self):
        x, _ = fixture("curve", 42)
        a = discover(x[:600], x[600:])
        b = discover(x[:600], x[600:] * 12 + 3)
        self.assertEqual(a["report"]["route"], b["report"]["route"])
        self.assertTrue(a["report"]["accepted"])
        self.assertEqual(a["report"]["route"], "relationship")
        for u, v in zip(a["report"]["stages"], b["report"]["stages"]):
            self.assertEqual(
                {k: j for k, j in u.items() if k != "elapsed_ms"},
                {k: j for k, j in v.items() if k != "elapsed_ms"},
            )

    def test_options_and_fallback(self):
        x, _ = fixture("null", 32)
        for mode in ("off", "auto", "on"):
            v = discover(x[:600], x[600:], relationships=mode)
            self.assertFalse(v["flags"].any())
            np.testing.assert_array_equal(v["scores"], v["raw_scores"])
            self.assertIsNone(v["neighborhood"])
            self.assertEqual(
                v["report"]["stages"][3]["decision"], "run" if mode == "on" else "skip"
            )
        for bad in (x[:30], x[:80] * 0, x[:80] * np.nan):
            with self.assertRaises(ValueError):
                discover(bad, x[600:])

    def test_shift_boundary_and_direction(self):
        x, truth = fixture("sensor", 57001)
        for sign in (1, -1):
            data = x.copy()
            data[:, 0] = 5 + sign * data[:, 0]
            old = discover(data[:600], data[600:], seed=57001, legacy=True)
            new = discover(data[:600], data[600:], seed=57001)
            altered = discover(data[:600], data[600:] * 100, seed=57001)
            self.assertTrue(new["report"]["accepted"])
            calibration = new["report"]["stages"][4]
            self.assertEqual(calibration["candidate"]["sign"], sign)
            self.assertEqual(
                calibration["threshold"], altered["report"]["stages"][4]["threshold"]
            )
            np.testing.assert_array_equal(
                new["flags"], new["scores"] > calibration["threshold"]
            )
            self.assertGreater(
                (new["flags"] & truth[600:]).sum(), (old["flags"] & truth[600:]).sum()
            )
            self.assertLessEqual((new["flags"] & ~truth[600:]).sum(), 3)
            self.assertGreaterEqual(calibration["calibration_gain"], np.log(10))

    def test_shift_is_not_masked_by_unrelated_skew(self):
        x, truth = fixture("sensor", 57001)
        x[:, 3:6] = np.random.default_rng(12).lognormal(size=(len(x), 3))
        result = discover(x[:600], x[600:], seed=57001)
        evidence = result["report"]["stages"][4]
        self.assertGreater(evidence["eligible"], 1)
        self.assertTrue(result["report"]["accepted"])
        self.assertGreater((result["flags"] & truth[600:]).sum(), 30)
        # Calibration has no say in which direction is nominated.
        x[400:600, 0] = 0
        second = discover(x[:600], x[600:], seed=57001)
        self.assertEqual(
            second["report"]["stages"][4]["candidate"], evidence["candidate"]
        )
        self.assertFalse(second["flags"].any())

    def test_skew_regression_and_abstention(self):
        x = np.random.default_rng(61228).lognormal(size=(1200, 8))
        old = discover(x[:600], x[600:], seed=61228, legacy=True)
        self.assertEqual(old["report"]["flagged"], 56)
        for sign in (1, -1):
            data = 10 + sign * x
            result = discover(data[:600], data[600:], seed=61228)
            self.assertFalse(result["report"]["accepted"])
            self.assertFalse(result["flags"].any())
            np.testing.assert_array_equal(result["scores"], result["raw_scores"])

    def test_csv(self):
        with tempfile.TemporaryDirectory() as folder:
            file = Path(folder) / "table.csv"
            out = Path(folder) / "result"
            x, _ = fixture("sensor", 42)
            np.savetxt(file, x[:200, :3], delimiter=",", header="a,b,c", comments="")
            report = analyze(file, ["b", "c"], out)
            self.assertEqual(report["scored_rows"], 100)
            self.assertEqual(len((out / "ranked.csv").read_text().splitlines()), 101)
            self.assertTrue((out / "fit.json").exists())
            self.assertFalse((out / "neighborhoods.csv").exists())
            with self.assertRaises(FileExistsError):
                analyze(file, ["a", "b"], out)
            with self.assertRaises(ValueError):
                analyze(file, ["a", "unavailable"], out / "missing")


def main():
    tests = unittest.defaultTestLoader.loadTestsFromTestCase(CheckDiscovery)
    if not unittest.TextTestRunner(verbosity=2).run(tests).wasSuccessful():
        raise SystemExit(1)
    OUT.mkdir(exist_ok=True)
    examples, points, traces, rows = {}, {}, {}, []
    warm, _ = sensor(0)
    predict(0, warm[:128], warm[128:256])
    for case in CASES:
        for seed in SEEDS:
            result, report = trial(case, seed, examples, points)
            rows.extend(result)
            traces.setdefault(case, {})[str(seed)] = report
            print(
                case,
                seed,
                report["route"],
                report["accepted"],
                report["flagged"],
                flush=True,
            )
    write_csv("runs.csv", rows)
    write_csv("summary.csv", aggregate(rows))
    for name, obj in (("example", examples), ("points", points), ("traces", traces)):
        (OUT / f"{name}.json").write_text(
            json.dumps(obj, allow_nan=False, separators=(",", ":")) + "\n"
        )
    stress = list(null_stress())
    write_csv("null_stress.csv", stress)
    for name in ("normal", "student_t4", "lognormal"):
        r = [s for s in stress if s["distribution"] == name]
        print(name, sum(s["accepted"] for s in r), sum(s["false_alarms"] for s in r))
    requested = discover(warm[:600], warm[600:], relationships="on", neighborhoods=True)
    plain = discover(warm[:600], warm[600:], relationships="on")
    np.testing.assert_array_equal(requested["flags"], plain["flags"])
    np.testing.assert_array_equal(requested["scores"], plain["scores"])
    geo = requested["neighborhood"]
    assert np.isfinite(geo["coords"]).all() and len(geo["groups"]) == 600
    (OUT / "neighborhood_request.json").write_text(
        json.dumps(
            {
                "report": requested["report"],
                "coords": geo["coords"].round(5).tolist(),
                "groups": geo["groups"].tolist(),
            },
            allow_nan=False,
        )
        + "\n"
    )


if __name__ == "__main__":
    main()
