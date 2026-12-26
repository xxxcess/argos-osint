"""Check accounting invariants, paired replay and training separation."""

from pathlib import Path
import pandas as pd
import argparse
from price_run import load
from price_stop import BUDGETS, PRICES, source


def audit(root, previous=None):
    paths = load(root)
    df = pd.read_csv(root / "decisions.csv")
    fits = pd.read_csv(root / "fits.csv")
    assert len(paths) == 176
    assert len(df) == (96 + 32) * 11 + 32 * 8
    for row in fits.itertuples():
        assert row.model == "bbk" or all(
            source(s) != row.model for s in row.sources.split()
        )
    for row in df.itertuples():
        path = paths[row.domain, row.panel, row.rep, row.arm]
        obs = path[BUDGETS.index(row.pct)]
        assert row.hits == obs["hits"] and row.retained == len(obs["payload"])
        assert (
            row.cpu_ms * 1e6 + 1 >= obs["cpu_ns"]
            and row.wall_ms * 1e6 + 1 >= obs["wall_ns"]
        )
        assert (
            row.observations == obs["observations"]
            and row.obs_bytes == obs["obs_bytes"]
        )
        if row.domain == "seattle_proxy":
            assert row.observations == row.targets_read + 4383
        if row.panel == "real":
            assert row.obs_bytes == 8 * row.observations
        else:
            assert (
                row.rank_calls == row.targets_read
                and row.retained == 11040 + 4 * row.targets_read
            )
    learned = df[df.method.isin(PRICES)].pivot(
        index=["domain", "panel", "rep"], columns="method", values="pct"
    )
    assert (learned.frugal <= learned.balanced).all() and (
        learned.balanced <= learned.evidence
    ).all()
    assert not (df.panel == "fit").any()
    if previous:
        for rep in range(8):
            old = pd.read_csv(previous / f"bbk{rep}.csv")
            for (panel, d, arm, pct), g in old[
                old.arm.isin(["shared", "round_robin"])
            ].groupby(["panel", "domain", "arm", "budget"]):
                r = paths[d, panel, rep, arm][BUDGETS.index(pct)]
                assert (
                    r["hits"] == g.hits.sum()
                    and r["goal"] == g.targets.sum()
                    and r["probes"] == g.probes.sum()
                )
        print("448 prior BBK prefixes matched hits, targets and probe counts.")
    print(
        len(df),
        "decisions. Paired accounting, source exclusions and price monotonicity verified.",
    )


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("root", type=Path)
    p.add_argument("--previous", type=Path)
    args = p.parse_args()
    audit(args.root, args.previous)
