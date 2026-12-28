"""Validate paired experimental outputs. Run with the directory of CSVs."""

from pathlib import Path
import argparse
import numpy as np
import pandas as pd
from scipy.stats import t

BUDGETS = [1, 5, 10, 25, 50, 75, 100]


def summarize(root):
    df = pd.concat([pd.read_csv(root / f"bbk{r}.csv") for r in range(8)])
    keys = ["panel", "domain", "rep", "arm", "budget"]
    assert len(df) == 8 * 2 * 2 * 4 * 60 * 7
    assert (df.pool_rank_calls == df.pool_actions).all()
    assert (df.hits <= df.targets).all() and (df.hits <= df.probes).all()
    assert not df.duplicated(keys + ["case"]).any()
    assert df.groupby(["rep", "case", "budget"]).targets.nunique().eq(1).all()
    assert df.groupby(["rep", "case", "budget"]).arm.nunique().eq(4).all()
    assert df[df.budget == 100].groupby(["rep", "case"]).hits.nunique().eq(1).all()
    assert df.groupby(["rep", "case", "arm"]).hits.diff().dropna().ge(0).all()
    agg = df.groupby(keys).agg(
        hits=("hits", "sum"),
        targets=("targets", "sum"),
        probes=("probes", "sum"),
        actions=("pool_actions", "first"),
        screens=("pool_screen_scores", "first"),
    )
    agg["recall"] = agg.hits / agg.targets
    agg.reset_index().groupby(["panel", "domain", "budget", "arm"])[
        ["recall", "actions", "probes", "screens"]
    ].mean().to_csv(root / "budget.csv")
    f = df.groupby(["panel", "domain", "budget", "family", "arm"])[
        ["hits", "targets", "probes"]
    ].sum()
    f["recall"] = f.hits / f.targets
    f.to_csv(root / "families.csv")
    curves = agg.recall.unstack("budget")[BUDGETS]
    assert curves.notna().all().all()
    auc = pd.Series(
        np.trapezoid(
            np.c_[np.zeros(len(curves)), curves.values], np.r_[0, BUDGETS] / 100, axis=1
        ),
        index=curves.index,
    )
    contrasts = []
    for (panel, domain), g in auc.unstack("arm").groupby(level=[0, 1]):
        for arm in ["shared", "transfer", "linear", "round_robin"]:
            diff = g[arm] - g.round_robin
            error = t.ppf(0.975, 7) * diff.sem()
            contrasts.append(
                dict(
                    panel=panel,
                    domain=domain,
                    arm=arm,
                    area=g[arm].mean(),
                    gain=diff.mean(),
                    low=diff.mean() - error,
                    high=diff.mean() + error,
                    wins=(diff > 0).sum(),
                )
            )
    pd.DataFrame(contrasts).to_csv(root / "area.csv", index=False)
    tab = pd.read_csv(root / "tables.csv")
    assert len(tab) == 3 * 5 * 24 * 7
    assert tab[tab.pct == 100].recall.eq(1).all()
    tab.groupby(["table", "pct", "arm"])[
        [
            "recall",
            "absolute_error_sd",
            "within_tolerance",
            "ancillary_cells",
            "screens",
        ]
    ].mean().to_csv(root / "table-summary.csv")
    d = pd.read_csv(root / "drift.csv")
    assert len(d) == 4 * 32 * 7 * 2
    dr = d.groupby(["pct", "arm"])[["hits", "false_alarms", "missed"]].sum()
    dr["recall"] = dr.hits / (dr.hits + dr.missed)
    dr["precision"] = dr.hits / (dr.hits + dr.false_alarms)
    dr["f1"] = 2 * dr.hits / (2 * dr.hits + dr.false_alarms + dr.missed)
    dr["false_per_replay"] = dr.false_alarms / 32
    dr.to_csv(root / "drift-summary.csv")
    print(
        "Verified",
        len(df),
        "BBK observations,",
        len(tab),
        "table trials and",
        len(d),
        "series trials at nested budgets.",
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    summarize(parser.parse_args().root)
