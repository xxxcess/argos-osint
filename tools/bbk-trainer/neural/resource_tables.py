"""Offline directed table sampling. Targets are hidden until a probe.

All table lengths and physical positions are free metadata. Screened arms
also read Seattle wind and both temperatures for every day, charged as three
ancillary cells per row. No weather labels, target-derived side columns or
future stream claims. This is a random-access table test. The active sampling
mask and score buffers scale with table size, although retained statistics do not.
"""

import argparse
from importlib.util import find_spec
from pathlib import Path
import numpy as np
import pandas as pd
from resource_policy import Allocator, Memory

BUDGETS = (1, 5, 10, 25, 50, 75, 100)
ARMS = ("uniform", "stratified", "cheap", "shared", "protected")


def sources():
    sm = Path(find_spec("statsmodels").origin).parent / "datasets"
    vg = Path(find_spec("vega_datasets").origin).parent / "_data"
    co2 = pd.read_csv(sm / "co2/co2.csv")
    yield "weekly_co2", co2.co2.to_numpy(), 52, None
    f = pd.read_csv(sm / "fertility/fertility.csv")
    # Exclude the two entirely empty trailing years by schema, not policy.
    years = [str(y) for y in range(1960, 2012)]
    yield "fertility", f[years].to_numpy().ravel(), len(years), None
    w = pd.read_csv(vg / "seattle-weather.csv")
    wind = w.wind.rank(pct=True).to_numpy()
    narrow = (w.temp_max - w.temp_min).rank(pct=True, ascending=False).to_numpy()
    yield "seattle_25mm", w.precipitation.to_numpy(), 30, (wind, narrow)


def cues(ids, observed, block, side, *, features=True):
    """Observed positive neighbors, block evidence, support and proxy strength."""
    groups = np.arange(len(observed)) // block
    selected = groups[ids]
    near = np.zeros(len(ids))
    for offset in (-3, -2, -1, 1, 2, 3):
        j = (ids + offset).clip(0, len(observed) - 1)
        near = np.maximum(
            near, ((observed[j] == 1) & (groups[j] == selected)) / abs(offset)
        )
    if side is not None:
        wind, narrow = side
        signal = wind[ids]
        dev = narrow[ids]
        cheap = 0.5 * signal + 0.3 * dev + 0.2 * near
        if not features:
            return cheap, None
    good = np.bincount(groups, weights=observed == 1)[selected]
    seen = np.bincount(groups, weights=observed >= 0)[selected]
    density = good / (1 + seen)
    if side is None:
        cheap = 0.65 * near + 0.35 * density
        if not features:
            return cheap, None
        signal = np.maximum(near, density)
        dev = signal
        link = near
    else:
        link = signal * dev
    support = seen / (1 + seen)
    return cheap, np.column_stack(
        (
            signal,
            dev,
            link,
            support,
            1 - support,
            np.maximum(density, near),
            np.full(len(ids), 0.7),
            np.full(len(ids), 0.7),
        )
    )


def sample(values, block, side, arm, seed, model):
    n = len(values)
    rng = np.random.default_rng(seed)
    # A stratified pass starts with one independently shuffled record per block.
    if arm == "stratified":
        order = np.concatenate(
            [
                rng.permutation(np.arange(i, min(n, i + block)))
                for i in range(0, n, block)
            ]
        )
        order = order[np.lexsort((rng.random(n), np.arange(n) % block))]
    else:
        order = rng.permutation(n)
    mask = np.full(n, -1, dtype=np.int8)
    memory = Memory()
    screens = 0
    # An independent, prespecified random tenth is off limits to targeting.
    # Its running mean survives without storing any observed values.
    hold = round(n * 0.1)
    representative = Memory()
    visited = 0

    def probe(ids, other=None):
        for i in ids:
            assert mask[i] < 0
            value = values[i]
            hit = bool(np.isnan(value) if side is None else value >= 25)
            mask[i] = hit
            memory.add(int(i), value, hit)
            if other is not None:
                other.add(int(i), value, hit)

    for pct in (1, 2, 3, 5, 7, 10, 15, 20, 25, 35, 50, 65, 75, 90, 100):
        cap = round(pct * n / 100)
        previous = memory.n + memory.missing
        needed = cap - previous
        if arm in ("uniform", "stratified"):
            probe(order[previous:cap])
            estimate = memory.mean
        elif arm == "protected":
            end = min(hold, round(0.4 * cap))
            probe(order[visited:end], representative)
            visited = end
            available = order[hold:]
            ids = available[mask[available] < 0]
            need = cap - memory.n - memory.missing
            # The reserve is exhausted by 25%. Keep a random exploration
            # floor on the remainder when extending an investigation.
            explore = round(0.2 * need) if end == hold else 0
            focus = need - explore
            if focus:
                scores, _ = cues(ids, mask, block, side, features=False)
                screens += len(ids)
                probe(ids[np.argsort(-scores, kind="stable")[:focus]])
            if explore:
                probe(ids[mask[ids] < 0][:explore])
            estimate = (
                memory.mean
                if pct == 100
                else (representative.mean if representative.n else np.nan)
            )
        else:
            ids = order[mask[order] < 0]
            reserve = max(1, round(0.35 * needed))
            if pct == 1 and side is None:
                reserve = needed
            if pct == 100:
                reserve = needed
            focus = needed - reserve
            if focus:
                scores, x = cues(ids, mask, block, side, features=arm == "shared")
                screens += len(ids)
                if arm == "shared":
                    scores = model.score(x)
                probe(ids[np.argsort(-scores, kind="stable")[:focus]])
            # Known census plus an independent simple random estimate of its complement.
            # Ratio-estimation correction for unequal inclusion and missing values.
            rem = np.flatnonzero(mask < 0)
            total = memory.n * memory.mean
            count = memory.n
            fresh = Memory()
            probe(rng.choice(rem, reserve, replace=False), fresh)
            mass = fresh.n * len(rem) / reserve
            estimate = (
                (total + fresh.mean * mass) / (count + mass) if count + mass else np.nan
            )
        if pct in BUDGETS:
            recovered = Memory.restore(memory.snapshot())
            assert recovered.n + recovered.missing == cap
            yield dict(
                pct=pct,
                probes=cap,
                hits=recovered.hits,
                mean=estimate if recovered.n else np.nan,
                raw_mean=recovered.mean if recovered.n else np.nan,
                screens=screens,
                ancillary_cells=(
                    3 * n
                    if side is not None and arm in ("cheap", "shared", "protected")
                    else 0
                ),
            )


def run(model, seeds=24):
    rows = []
    for table, v, block, side in sources():
        for seed in range(74100, 74100 + seeds):
            for arm in ARMS:
                results = list(sample(v, block, side, arm, seed, model))
                # Join the evaluation truth only after each policy finishes sampling.
                goal = int(np.isnan(v).sum() if side is None else (v >= 25).sum())
                mu = np.nanmean(v)
                sd = np.nanstd(v)
                assert results[-1]["hits"] == goal and np.isclose(
                    results[-1]["mean"], mu
                )
                for r in results:
                    bias = (r["mean"] - mu) / sd
                    rows.append(
                        dict(
                            table=table,
                            seed=seed,
                            arm=arm,
                            **r,
                            goal=goal,
                            recall=r["hits"] / goal,
                            bias_sd=bias,
                            absolute_error_sd=abs(bias),
                            within_tolerance=int(abs(bias) <= 0.1)
                        )
                    )
    return pd.DataFrame(rows)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--model", type=Path, required=True)
    p.add_argument("--out", type=Path, default=Path("tables.csv"))
    args = p.parse_args()
    df = run(Allocator.load(args.model))
    df.to_csv(args.out, index=False)
    print(
        df[df.pct.isin([10, 25, 50])]
        .groupby(["table", "pct", "arm"])[
            ["recall", "bias_sd", "absolute_error_sd", "within_tolerance"]
        ]
        .mean()
        .round(3)
        .to_string()
    )
