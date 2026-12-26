"""Learn cross-source drift reserve from the value of additional observations."""

import argparse
from pathlib import Path
from tempfile import TemporaryDirectory
from time import process_time_ns
import numpy as np
import pandas as pd
from learn_drift import NAMES, REPS, budget, fit, ref_size, score, stratified
from price_real import CELL, Reader, drift_path, pack
from price_run import persist
from resource_drift import series, sustained
from resource_policy import Memory


def features(z):
    """Only the first reading in the open window enters the learned quote."""
    a = min(abs(z), 4.0)
    return (
        1.0,
        a,
        a * a,
        max(a - 0.5, 0),
        max(a - 1.0, 0),
        max(a - 1.5, 0),
        max(a - 2.0, 0),
    )


def sample_plan(rng, width):
    """Potential schedule for each quota shares the first, mandatory probe."""
    first = width // 4
    anchor = int(rng.integers(first))
    plans = [[anchor]]
    for extra in (1, 2, 3):
        bounds = [first + j * (width - first) // extra for j in range(extra + 1)]
        plans.append(
            [anchor] + [int(rng.integers(a, b)) for a, b in zip(bounds, bounds[1:])]
        )
    return plans


def alarm(z):
    return int(z >= 1) - int(z <= -1)


def train_reserve(fixtures, held, pct):
    """Counterfactual value fitting uses the other three histories only."""
    x = []
    y = []
    for source, (_, data, season, width) in fixtures.items():
        if source == held:
            continue
        start = ref_size(len(data), season)
        ref = np.array(data[:start]).reshape(-1, season)
        mu = ref.mean(axis=0)
        sigma = (ref - mu).std()
        size = (len(data) - start) // width * width
        windows = round(size * pct / 100) // width
        for w in range(windows):
            t = start + w * width
            block = [(data[i] - mu[i % season]) / sigma for i in range(t, t + width)]
            goal = sustained(block)
            for seed in range(16):
                rng = np.random.default_rng(935010 + seed + 16 * w)
                plans = sample_plan(rng, width)
                x.append(features(block[plans[0][0]]))
                values = []
                for plan in plans:
                    a = alarm(sum(block[i] for i in plan) / len(plan))
                    values.append(
                        int(a == goal and a != 0) - 0.5 * int(a != 0 and a != goal)
                    )
                y.append([v - values[0] for v in values[1:]])
    X = np.asarray(x)
    penalty = np.eye(X.shape[1]) * 2
    penalty[0, 0] = 0
    return np.linalg.solve(X.T @ X + penalty, X.T @ np.asarray(y))


def quota(z, remaining, windows, model):
    """Clip the live reserve against remaining coverage and read capacity."""
    low = max(1, remaining - 4 * (windows - 1))
    high = min(4, remaining - (windows - 1))
    if not low <= high:
        raise ValueError("infeasible read quota")
    scores = features(z) @ model
    # Fixed pacing penalty, same across sources. One level of slack permits
    # skipping extras on easy windows and buying more on uncertain ones.
    return max(
        range(low, high + 1),
        key=lambda n: (scores[n - 2] if n > 1 else 0.0)
        - 0.04 * (n - remaining / windows) ** 2,
    )


def reserve(source, season, width, rep, pct, model):
    reader = Reader()
    n = len(source) // CELL.size
    prefix = ref_size(n, season)
    phases = [Memory() for _ in range(season)]
    for i in range(prefix):
        phases[i % season].add(i, reader.get(source, i))
    sigma = (sum(m.m2 for m in phases) / prefix) ** 0.5
    means = [m.mean for m in phases]
    if not sigma > 0:
        raise ValueError("zero variance")
    size = (n - prefix) // width * width
    reads = budget(size, rep)
    windows = round(size * pct / 100) // width
    left = reads
    rng = np.random.default_rng(627000 + rep)
    shift = int(rng.integers(windows))
    alarms = bytearray()
    varied = 0
    previous = -1
    for w in range(windows):
        plans = sample_plan(rng, width)
        anchor = prefix + w * width + plans[0][0]
        assert anchor > previous
        previous = anchor
        z = (reader.get(source, anchor) - means[anchor % season]) / sigma
        fixed = ((w + 1) * reads + shift) // windows - (w * reads + shift) // windows
        take = fixed if model is None else quota(z, left, windows - w, model)
        varied += int(take != fixed)
        left -= take
        m = Memory()
        m.add(anchor, z)
        for slot in plans[take - 1][1:]:
            i = prefix + w * width + slot
            assert i > previous
            previous = i
            m.add(i, (reader.get(source, i) - means[i % season]) / sigma)
        alarms.append(1 + alarm(m.mean))
    assert left == 0 and previous < prefix + round(size * pct / 100)
    payload = pack(means + [sigma]) + Memory().snapshot() + bytes(alarms)
    return dict(reader.snapshot(pct, reads, payload), varied=varied, windows=windows)


def run(out):
    fixtures = dict(zip(NAMES, series(), strict=True))
    records = []
    io = []
    fits = []
    with TemporaryDirectory(dir=out) as tmp:
        dest = Path(tmp) / "alarms.bin"
        for d, args in fixtures.items():
            _, x, s, w = args
            source = pack(x)
            thresholds = {}
            models = {}
            for pct in (75, 100):
                thresholds[pct], threshold_cpu = fit(fixtures, d, pct)
                start = process_time_ns()
                model = train_reserve(fixtures, d, pct)
                cpu = process_time_ns() - start
                # Poisoned held-out history cannot influence fitted coefficients.
                assert np.array_equal(
                    model, train_reserve({**fixtures, d: (None, [], 0, 0)}, d, pct)
                )
                models[pct] = model
                fits.append(
                    dict(
                        domain=d,
                        pct=pct,
                        train_cpu_ms=cpu / 1e6,
                        policy_bytes=model.nbytes,
                        weights=model.tolist(),
                        threshold=thresholds[pct],
                        threshold_cpu_ms=threshold_cpu / 1e6,
                        training=" ".join(k for k in fixtures if k != d),
                    )
                )
            for rep in range(REPS):
                size, seq = drift_path(source, s, w, rep)
                paths = {"fixed75": next(r for r in seq if r["pct"] == 75)}
                for pct in (75, 100):
                    paths[f"stat{pct}"] = stratified(source, s, w, rep, pct, 1.0)
                    paths[f"learned{pct}"] = stratified(
                        source, s, w, rep, pct, thresholds[pct]
                    )
                    paths[f"reserve{pct}"] = reserve(source, s, w, rep, pct, None)
                    paths[f"dynamic{pct}"] = reserve(
                        source, s, w, rep, pct, models[pct]
                    )
                assert {r["observations"] for r in paths.values()} == {
                    ref_size(len(x), s) + budget(size, rep)
                }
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
                    records.append(
                        dict(
                            domain=d,
                            rep=rep,
                            method=method,
                            pct=r["pct"],
                            hits=h,
                            goal=g,
                            errors=e,
                            varied=r.get("varied", 0),
                            windows=round(size * r["pct"] / 100) // w,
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
        len(df) == 4 * REPS * 9
        and df.groupby(["domain", "rep"]).goal.nunique().max() == 1
    )
    assert df.groupby(["domain", "rep", "pct"]).retained.nunique().max() == 1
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
                "varied",
                "windows",
            ]
        ].sum()
        / REPS
    )
    agg["recall"] = agg.hits / agg.goal
    agg["f1"] = 2 * agg.hits / (agg.goal + agg.hits + agg.errors)
    agg.to_csv(out / "drift-summary.csv")
    print(agg.to_string())


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--out", type=Path, default=Path("dynamic"))
    out = p.parse_args().out
    out.mkdir(parents=True, exist_ok=True)
    run(out)
