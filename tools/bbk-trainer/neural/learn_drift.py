"""Offline chronological drift reallocation with source-held-out sensitivity."""

import argparse
from pathlib import Path
from tempfile import TemporaryDirectory
from time import process_time_ns
import numpy as np
import pandas as pd
from price_real import CELL, Reader, drift_path, pack
from price_run import persist
from resource_drift import series, sustained
from resource_policy import Memory

NAMES = ("drift_nile", "drift_unemp", "drift_elec", "drift_nino")
GRID = (1.0, 0.95, 0.90, 0.85, 0.80, 0.75, 1.05, 1.10)
REPS = 12


def ref_size(n, season):
    return n // (5 * season) * season


def budget(size, rep):
    """Reproduce the existing quarter-rate controller's count without source reads."""
    elapsed = round(size * 0.75)
    slots = np.random.default_rng(84000 + rep).integers(4, size=(elapsed + 3) // 4)
    return sum(j * 4 + int(slot) < elapsed for j, slot in enumerate(slots))


def stratified(source, season, width, rep, pct, threshold):
    reader = Reader()
    n = len(source) // CELL.size
    prefix = ref_size(n, season)
    phases = [Memory() for _ in range(season)]
    for i in range(prefix):
        phases[i % season].add(i, reader.get(source, i))
    sigma = (sum(m.m2 for m in phases) / prefix) ** 0.5
    if not sigma > 0:
        raise ValueError("zero variance")
    means = [m.mean for m in phases]
    size = (n - prefix) // width * width
    reads = budget(size, rep)
    windows = round(size * pct / 100) // width
    rng = np.random.default_rng(452000 + rep)
    shift = int(rng.integers(windows))
    alerts = bytearray()
    for w in range(windows):
        count = ((w + 1) * reads + shift) // windows - (w * reads + shift) // windows
        if not 1 <= count <= width:
            raise ValueError("unsupported window count")
        m = Memory()
        for k in range(count):
            slot = int(rng.integers(k * width // count, (k + 1) * width // count))
            t = prefix + w * width + slot
            m.add(t, (reader.get(source, t) - means[t % season]) / sigma)
        alerts.append(1 + int(m.mean >= threshold) - int(m.mean <= -threshold))
    # All decisions in a completed window are final. No live partial window.
    payload = pack(means + [sigma]) + Memory().snapshot() + bytes(alerts)
    return reader.snapshot(pct, reads, payload)


def score(row, args):
    """Only the offline evaluator may inspect hidden timestamps."""
    _, x, season, width = args
    prefix = ref_size(len(x), season)
    ref = np.frombuffer(row["payload"], dtype="<f8", count=season + 1)
    labels = [
        sustained([(x[i] - ref[i % season]) / ref[-1] for i in range(t, t + width)])
        for t in range(prefix, len(x) - width + 1, width)
    ]
    alarms = row["payload"][ref.nbytes + len(Memory().snapshot()) :]
    assert len(alarms) == round(len(labels) * width * row["pct"] / 100) // width
    hits = sum(v != 0 and a - 1 == v for v, a in zip(labels, alarms))
    return hits, sum(v != 0 for v in labels), sum(a != 1 for a in alarms) - hits


def fit(fixtures, held, pct):
    """Fit a scalar threshold by macro F1 on the other three histories."""
    scores = []
    start = process_time_ns()
    for threshold in GRID:
        utility = []
        for d, args in fixtures.items():
            if d == held:
                continue
            _, x, s, w = args
            source = pack(x)
            h, g, e = np.sum(
                [
                    score(stratified(source, s, w, rep, pct, threshold), args)
                    for rep in range(REPS)
                ],
                axis=0,
            )
            utility.append(2 * h / (g + h + e))
        assert len(utility) == 3
        scores.append(np.mean(utility))
    return GRID[int(np.argmax(scores))], process_time_ns() - start


def run(out):
    fixtures = dict(zip(NAMES, series(), strict=True))
    records = []
    io = []
    fits = []
    with TemporaryDirectory(dir=out) as tmp:
        dest = Path(tmp) / "alerts.bin"
        for d, args in fixtures.items():
            _, x, s, w = args
            source = pack(x)
            limits = {}
            for pct in (75, 100):
                limits[pct], cpu = fit(fixtures, d, pct)
                fits.append(
                    dict(
                        domain=d,
                        pct=pct,
                        threshold=limits[pct],
                        train_cpu_ms=cpu / 1e6,
                        policy_bytes=CELL.size,
                        training=" ".join(k for k in fixtures if k != d),
                    )
                )
            for rep in range(REPS):
                size, seq = drift_path(source, s, w, rep)
                fixed = next(r for r in seq if r["pct"] == 75)
                assert fixed["targets_read"] == budget(size, rep)
                paths = {"fixed75": fixed}
                for pct in (75, 100):
                    for mode, t in [("stat", 1.0), ("learned", limits[pct])]:
                        paths[f"{mode}{pct}"] = stratified(source, s, w, rep, pct, t)
                assert len({r["observations"] for r in paths.values()}) == 1
                assert (
                    fixed["observations"] == ref_size(len(x), s) + fixed["targets_read"]
                )
                for method, r in paths.items():
                    trials = [persist(dest, r["payload"]) for _ in range(3)]
                    for trial, (cc, ww, ret, disk) in enumerate(trials):
                        io.append(
                            dict(
                                domain=d,
                                rep=rep,
                                method=method,
                                trial=trial,
                                cpu_ns=cc,
                                wall_ns=ww,
                                retained=ret,
                                allocated=disk,
                            )
                        )
                    cs, ws, ret, disk = sorted(trials, key=lambda v: v[0])[1]
                    h, g, e = score(r, args)
                    assert ret == len(r["payload"]) and h <= g
                    records.append(
                        dict(
                            domain=d,
                            rep=rep,
                            method=method,
                            pct=r["pct"],
                            hits=h,
                            goal=g,
                            errors=e,
                            recall=h / g,
                            f1=2 * h / (g + h + e),
                            observations=r["observations"],
                            obs_bytes=r["obs_bytes"],
                            targets_read=r["targets_read"],
                            retained=ret,
                            allocated=disk,
                            cpu_ms=(r["cpu_ns"] + cs) / 1e6,
                            wall_ms=(r["wall_ns"] + ws) / 1e6,
                            write_cpu_us=cs / 1e3,
                        )
                    )
    df = pd.DataFrame(records)
    assert (
        len(df) == 4 * REPS * 5
        and df.groupby(["domain", "rep"]).goal.nunique().max() == 1
    )
    df.to_csv(out / "drift.csv", index=False)
    pd.DataFrame(io).to_csv(out / "drift-io.csv", index=False)
    pd.DataFrame(fits).to_csv(out / "drift-fits.csv", index=False)
    agg = (
        df.groupby("method")[
            [
                "hits",
                "goal",
                "errors",
                "observations",
                "obs_bytes",
                "retained",
                "allocated",
                "cpu_ms",
                "wall_ms",
            ]
        ].sum()
        / REPS
    )
    agg["recall"] = agg.hits / agg.goal
    agg["f1"] = 2 * agg.hits / (agg.goal + agg.hits + agg.errors)
    agg.to_csv(out / "drift-summary.csv")
    print(agg.to_string())
    print(
        df.groupby(["domain", "method"])[["recall", "errors", "f1"]].mean().to_string()
    )


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--out", type=Path, default=Path("learned"))
    out = p.parse_args().out
    out.mkdir(parents=True, exist_ok=True)
    run(out)
