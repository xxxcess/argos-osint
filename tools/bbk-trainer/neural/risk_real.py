"""Matched-budget BBK-to-archive transfer. Only public observations drive reserve."""

import argparse
from pathlib import Path
from tempfile import TemporaryDirectory
from math import ceil
import numpy as np
import pandas as pd
from risk_policy import Risk, fit_policies
from dyn_tables import fit_policy, dynamic_path
from learn_tables import STEPS, path, pick, side_info, Reader, hidden
from dyn_drift import sample_plan, alarm, reserve, train_reserve
from learn_drift import NAMES, REPS, budget, ref_size, score, stratified
from resource_tables import cues
from resource_drift import series
from price_real import pack, tables, CELL, drift_path
from resource_policy import Memory
from price_run import persist


def table_transfer(fixture, seed, policy: Risk):
    src, block, weather = fixture
    rd = Reader()
    n = len(src) // CELL.size
    side = side_info(rd, n, weather)
    order = np.random.default_rng(seed).permutation(n)
    mask = np.full(n, -1, np.int8)
    mem, ref = Memory(), Memory()
    hold = round(n * 0.1)
    visited = protected = used = 0

    def probe(ids, base=False):
        for i in ids:
            assert mask[i] < 0
            value, hit = hidden(rd, src, i, weather is not None)
            mask[i] = hit
            mem.add(i, value, hit)
            if base:
                ref.add(i, value, hit)

    for pct in STEPS:
        cap = round(n * pct / 100)
        end = min(hold, round(0.4 * cap))
        probe(order[visited:end], True)
        visited = end
        ids = order[hold:]
        ids = ids[mask[ids] < 0]
        need = cap - rd.count
        explore = round(0.2 * need) if end == hold else 0
        focus = need - explore
        cheap, x = cues(ids, mask, block, side)
        risk = policy.risk(x)
        assert np.all((0 <= risk) & (risk <= 1))
        floor = ceil(0.1 * focus)
        pressure = float(np.partition(risk, -focus)[-focus:].mean())
        quota = policy.quota(focus, pressure)
        assert floor <= quota <= ceil(0.3 * focus)
        protected += floor
        used += quota
        # Protect low-support blocks first, then let risk rank the discretionary slots.
        probe(ids[pick(x[:, 4], floor)])
        free = mask[ids] < 0
        if quota > floor:
            probe(ids[free][pick(risk[free], quota - floor)])
            free = mask[ids] < 0
        probe(ids[free][pick(cheap[free], focus - quota)])
        if explore:
            probe(ids[mask[ids] < 0][:explore])
        assert rd.count == cap
        if pct in (1, 5, 10, 25, 50, 75):
            result = rd.snapshot(pct, cap, mem.snapshot() + ref.snapshot())
    return dict(result, protected=protected, reserve=used)


def stream_take(policy, z, left, windows):
    # Public anchor only. No unobserved recency or persistence.
    mag = min(1.0, abs(z) / 2)
    ambiguity = max(0.0, 1.0 - abs(abs(z) - 1.0))
    x = np.array([[mag, mag, ambiguity, 0.25, ambiguity, 0.5, 0.7, 0.7]])
    risk = float(policy.risk(x)[0])
    assert 0 <= risk <= 1
    low = max(1, left - 4 * (windows - 1))
    high = min(4, left - (windows - 1))
    if low > high:
        raise ValueError("infeasible coverage")
    target = round(left / windows + 2 * (risk - 0.5))
    return min(high, max(low, target))


def stream_transfer(src, s, w, rep, pct, policy):
    rd = Reader()
    prefix = ref_size(len(src) // CELL.size, s)
    phases = [Memory() for _ in range(s)]
    for i in range(prefix):
        phases[i % s].add(i, rd.get(src, i))
    sigma = (sum(m.m2 for m in phases) / prefix) ** 0.5
    means = [m.mean for m in phases]
    size = (len(src) // CELL.size - prefix) // w * w
    reads = budget(size, rep)
    windows = round(size * pct / 100) // w
    left = reads
    rng = np.random.default_rng(627000 + rep)
    shift = int(rng.integers(windows))
    alerts = bytearray()
    varied = 0
    prev = prefix - 1
    for j in range(windows):
        plans = sample_plan(rng, w)
        t = prefix + j * w
        i = t + plans[0][0]
        assert i > prev
        prev = i
        z = (rd.get(src, i) - means[i % s]) / sigma
        take = stream_take(policy, z, left, windows - j)
        fixed = ((j + 1) * reads + shift) // windows - (j * reads + shift) // windows
        varied += int(take != fixed)
        left -= take
        m = Memory()
        m.add(i, z)
        for offset in plans[take - 1][1:]:
            i = t + offset
            assert i > prev
            prev = i
            m.add(i, (rd.get(src, i) - means[i % s]) / sigma)
        alerts.append(1 + alarm(m.mean))
    assert (
        left == 0 and len(alerts) == windows and prev < prefix + round(size * pct / 100)
    )
    return dict(
        rd.snapshot(
            pct, reads, pack(means + [sigma]) + Memory().snapshot() + bytes(alerts)
        ),
        protected=windows,
        varied=varied,
    )


def charge(r, dest):
    c, w, retained, disk = sorted(persist(dest, r["payload"]) for _ in range(3))[1]
    return dict(
        cpu_ms=(r["cpu_ns"] + c) / 1e6,
        wall_ms=(r["wall_ns"] + w) / 1e6,
        reads=r["observations"],
        obs_bytes=r["obs_bytes"],
        retained=retained,
        disk=disk,
        protected=r.get("protected", 0),
        reserved=r.get("reserve", 0),
        varied=r.get("varied", 0),
    )


def run(out):
    out.mkdir(parents=True, exist_ok=True)
    policies = fit_policies()
    assert set(policies) == {"kingdoms", "infil", "shared"}
    dataset = {
        d: (pack(x), b, () if w is not None else None)
        for d, x, b, w in tables()
        if d != "seattle_proxy"
    }
    streams = dict(zip(NAMES, series(), strict=True))
    rows = []
    with TemporaryDirectory(dir=out) as tmp:
        dest = Path(tmp) / "answer"
        for d, f in dataset.items():
            fold = {"train": " ".join(sorted(set(dataset) - {d}))}
            model = fit_policy(d, dataset, fold)
            for rep in range(REPS):
                seed = 84000 + rep
                for arm in np.random.default_rng(seed).permutation(
                    ["stat", "reserve", "dynamic", *policies]
                ):
                    if arm in policies:
                        r = table_transfer(f, seed, policies[arm])
                    elif arm == "dynamic":
                        r = dynamic_path(f, seed, policy=model)
                    else:
                        r = path(f, seed, arm)
                    costs = charge(r, dest)
                    arr = np.frombuffer(f[0], "<f8")
                    goal = int((np.isnan(arr) if f[2] is None else arr >= 25).sum())
                    hits = Memory.restore(r["payload"][:184]).hits
                    ref = Memory.restore(r["payload"][184:])
                    mae = abs(
                        ref.missing / (ref.n + ref.missing) - np.isnan(arr).mean()
                    )
                    assert costs["reads"] == round(len(arr) * 0.75)
                    rows.append(
                        dict(
                            domain=d,
                            arm=arm,
                            rep=rep,
                            pct=75,
                            hits=hits,
                            goal=goal,
                            recall=hits / goal,
                            missing_mae=mae,
                            **costs
                        )
                    )
            print(d, flush=True)
        for d, fixture in streams.items():
            _, x, s, w = fixture
            src = pack(x)
            for pct in (75, 100):
                model = train_reserve(streams, d, pct)
                arms = ["stat", "reserve", "dynamic", *policies] + (
                    ["fixed75"] if pct == 75 else []
                )
                for rep in range(REPS):
                    for arm in np.random.default_rng(84000 + rep).permutation(arms):
                        if arm in policies:
                            r = stream_transfer(src, s, w, rep, pct, policies[arm])
                        elif arm == "stat":
                            r = stratified(src, s, w, rep, pct, 1.0)
                        elif arm == "fixed75":
                            r = next(
                                k
                                for k in drift_path(src, s, w, rep)[1]
                                if k["pct"] == 75
                            )
                        else:
                            r = reserve(
                                src, s, w, rep, pct, model if arm == "dynamic" else None
                            )
                        costs = charge(r, dest)
                        h, g, e = score(r, fixture)
                        rows.append(
                            dict(
                                domain=d,
                                arm=arm,
                                rep=rep,
                                pct=pct,
                                hits=h,
                                goal=g,
                                errors=e,
                                recall=h / g,
                                f1=2 * h / (g + h + e),
                                **costs
                            )
                        )
            print(d, flush=True)
    df = pd.DataFrame(rows)
    assert len(df) == 840 and not df.duplicated(["domain", "rep", "arm", "pct"]).any()
    assert (df.obs_bytes == df.reads * 8).all()
    assert (
        df.groupby(["domain", "rep", "pct"])[["reads", "retained", "goal"]]
        .nunique()
        .max()
        .max()
        == 1
    )
    assert df.groupby(["domain", "rep"]).missing_mae.nunique().max() == 1
    df.to_csv(out / "real.csv", index=False)
    means = df.drop(columns="rep").groupby(["domain", "pct", "arm"]).mean()
    means.to_csv(out / "real-means.csv")
    stream = df.dropna(subset=["errors"])
    totals = (
        stream.groupby(["pct", "arm"])[
            [
                "hits",
                "goal",
                "errors",
                "cpu_ms",
                "reads",
                "obs_bytes",
                "retained",
                "disk",
                "varied",
            ]
        ].sum()
        / REPS
    )
    totals["recall"] = totals.hits / totals.goal
    totals["f1"] = 2 * totals.hits / (totals.goal + totals.errors + totals.hits)
    totals.to_csv(out / "real-streams.csv")
    print(totals.round(4).to_string())
    print(
        means.dropna(subset=["missing_mae"])[
            [
                "recall",
                "reads",
                "protected",
                "reserved",
                "cpu_ms",
                "retained",
                "missing_mae",
            ]
        ]
        .round(5)
        .to_string()
    )


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--out", type=Path, default=Path("risk"))
    run(p.parse_args().out)
