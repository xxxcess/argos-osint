"""Real-source acquisition preflight with measured paired prefix comparisons."""

import argparse
from collections import defaultdict
from dataclasses import replace
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from time import perf_counter_ns, process_time_ns
import numpy as np
import pandas as pd
from price_real import traces, tables, pack, Reader, CELL
from price_run import persist, public, value, stop, train
from price_stop import BUDGETS, PRICES, family, source
from resource_policy import Memory

DOMAINS = (
    "weekly_co2",
    "fertility",
    "seattle_proxy",
    "seattle_blind",
    "drift_nile",
    "drift_elec",
    "drift_nino",
    "drift_unemp",
)


def preflight(targets, side_cells, cap, side_price=1.0):
    """Only schema metadata is available. Unit costs in target cell equivalents."""
    if (
        targets <= 0
        or cap < 0
        or side_cells < 0
        or not np.isfinite(side_price)
        or side_price < 0
    ):
        raise ValueError("invalid acquisition price or size")
    if side_cells == 0:
        return "unchanged"
    # All side cells are required before screening. Compare their lower
    # bound, without even charging for subsequent probes, with a full scan.
    if side_cells * side_price >= targets and cap >= targets:
        return "direct"
    if side_cells * side_price + round(0.75 * targets) > cap:
        return "blind"
    return "proxy"


def plan(name, n, method):
    if method not in ("priced", "cap75"):
        return name
    side = 3 * n if name == "seattle_proxy" else 0
    route = preflight(
        n, side, round(0.75 * n) if method == "cap75" else side + round(0.75 * n)
    )
    return {
        "unchanged": name,
        "blind": "seattle_blind",
        "proxy": "seattle_proxy",
        "direct": "direct",
    }[route]


def direct(source_bytes, rep):
    """Read every target once. Retain one fixed summary for the exact mean and count."""
    reader = Reader()
    m = Memory()
    n = len(source_bytes) // CELL.size
    for i in range(n):
        v = reader.get(source_bytes, i)
        m.add(i, v, v >= 25)
    snap = reader.snapshot(100, n, m.snapshot())
    # Evaluator only. No target totals or means supplied to the selector.
    x = np.frombuffer(source_bytes, dtype="<f8")
    stored = Memory.restore(snap["payload"])
    goal = int((x >= 25).sum())
    assert stored.hits == goal and np.isclose(x.mean(), stored.mean)
    return dict(
        **snap,
        domain="direct",
        capacity=n,
        rep=rep,
        hits=stored.hits,
        goal=goal,
        errors=0,
        quality=float(abs(stored.mean - x.mean()) / x.std())
    )


def fit(cache):
    previous = defaultdict(list)
    for r in json.loads((cache / "real.json").read_text()):
        r["payload"] = bytes.fromhex(r["payload"])
        previous[r["domain"], "real", r["rep"], "reference"].append(r)
    models = {}
    for d in DOMAINS:
        m, training = train(previous, d)
        assert source(d) not in set(map(source, training))
        models[d] = m
    return models


def collect(cache, out):
    models = fit(cache)
    plans = []
    # The Seattle fixture has a known row count in schema metadata. No column
    # contents, ranks, observed benefits or measurements enter this dispatch.
    for d in DOMAINS:
        for rep in range(12):
            for method in ("fixed75", "priced", "cap75", "balanced"):
                t = process_time_ns()
                w = perf_counter_ns()
                route = plan(d, 1461 if d.startswith("seattle") else 1, method)
                plans.append(
                    (
                        d,
                        rep,
                        method,
                        route,
                        process_time_ns() - t,
                        perf_counter_ns() - w,
                    )
                )
    # Time protected prefixes afresh, including the blind control and
    # counterfactual proxy route. Route decision already frozen above.
    measured = defaultdict(list)
    for r in traces():
        measured[r["domain"], r["rep"]].append(r)
    rain = pack(next(x for d, x, *_ in tables() if d == "seattle_blind"))
    assert len(rain) == 1461 * CELL.size
    for rep in range(12):
        measured["direct", rep] = [direct(rain, rep)]
    outputs = []
    io = []
    charges = {}
    with TemporaryDirectory(dir=out) as temp:
        dest = Path(temp) / "answer.bin"
        for d, rep, method, route, cpu, wall in plans:
            model = models[d]
            seq = measured[route, rep]
            if route == "direct":
                r = seq[0]
            elif method == "balanced":
                idx, c, w = stop(seq, method, model, PRICES["balanced"])
                cpu += c
                wall += w
                r = seq[idx]
            else:
                r = seq[BUDGETS.index(75)]
            key = (route, rep, r["pct"])
            if key not in charges:
                trials = [persist(dest, r["payload"]) for _ in range(3)]
                for i, (cc, ww, ret, disk) in enumerate(trials):
                    io.append(
                        dict(
                            route=route,
                            rep=rep,
                            pct=r["pct"],
                            trial=i,
                            cpu_ns=cc,
                            wall_ns=ww,
                            retained=ret,
                            allocated=disk,
                        )
                    )
                charges[key] = sorted(trials, key=lambda a: a[0])[1]
            cs, ws, retained, allocated = charges[key]
            total_cpu = r["cpu_ns"] + cpu + cs
            total_wall = r["wall_ns"] + wall + ws
            cost = model.cost(replace(public(r), cpu_ns=total_cpu, retained=retained))
            outputs.append(
                dict(
                    domain=d,
                    rep=rep,
                    method=method,
                    route=route,
                    pct=r["pct"],
                    hits=r["hits"],
                    goal=r["goal"],
                    errors=r["errors"],
                    recall=r["hits"] / r["goal"],
                    quality=r["quality"],
                    observations=r["observations"],
                    targets_read=r["targets_read"],
                    obs_bytes=r["obs_bytes"],
                    retained=retained,
                    allocated=allocated,
                    cpu_ms=total_cpu / 1e6,
                    wall_ms=total_wall / 1e6,
                    policy_cpu_us=cpu / 1e3,
                    write_cpu_us=cs / 1e3,
                    write_wall_us=ws / 1e3,
                    cost=cost,
                    **{"utility_" + k: value(r) - p * cost for k, p in PRICES.items()}
                )
            )
    df = pd.DataFrame(outputs)
    verify(df)
    df.to_csv(out / "real.csv", index=False)
    pd.DataFrame(io).to_csv(out / "real-io.csv", index=False)
    df.drop(columns=["rep", "route"]).groupby(["domain", "method"]).mean().to_csv(
        out / "real-summary.csv"
    )
    print(
        df.query("domain=='seattle_proxy'")
        .groupby("method")[
            [
                "recall",
                "observations",
                "retained",
                "cpu_ms",
                "wall_ms",
                "utility_balanced",
            ]
        ]
        .mean()
        .round(5)
        .to_string()
    )
    print("Verified", len(df), "paired decisions.")


def verify(df):
    assert preflight(100, 300, 375) == "direct"
    assert preflight(100, 300, 75) == "blind"
    assert preflight(100, 300, 375, 0.01) == "proxy"
    assert preflight(100, 0, 75) == "unchanged"
    assert (
        len(df) == 8 * 12 * 4 and not df.duplicated(["domain", "rep", "method"]).any()
    )
    assert (df.observations * 8 == df.obs_bytes).all()
    assert (df.allocated >= df.retained).all() and (df.cpu_ms > 0).all()
    assert (df.query("method=='fixed75'").pct == 75).all()
    for (d, r), group in df.groupby(["domain", "rep"]):
        z = group.set_index("method")
        fixed, chosen, cap = z.loc["fixed75"], z.loc["priced"], z.loc["cap75"]
        if d == "seattle_proxy":
            assert (
                chosen.observations == chosen.targets_read == 1461
                and chosen.hits == chosen.goal == 34
            )
            assert cap.observations == cap.targets_read == fixed.targets_read == 1096
            assert fixed.observations == 1096 + 4383
            assert (
                cap.hits
                == df.query(
                    "domain=='seattle_blind' and rep==@r and method=='fixed75'"
                ).hits.iloc[0]
            )
        else:
            for field in (
                "pct",
                "hits",
                "errors",
                "observations",
                "obs_bytes",
                "retained",
                "allocated",
            ):
                assert chosen[field] == fixed[field] == cap[field]


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--cache", type=Path, default=Path("priced"))
    p.add_argument("--out", type=Path, default=Path("acquisition"))
    args = p.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    collect(args.cache, args.out)
