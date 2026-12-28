"""Validate both reference receipts and summarize paired BBK experiments."""

import argparse
from pathlib import Path
import json
import numpy as np
import pandas as pd

ARMS = ("fixed75", "stat", "learned", "reserve", "combined")


def audit(root, prior, dynamic=False):
    arms = ARMS
    if dynamic:
        from dyn_bbk import ARMS as dynamic_arms

        arms = dynamic_arms
    data = []
    for rep in range(8):
        rows = json.loads((root / f"bbk{rep}.json").read_text())
        assert len(rows) == 4 * len(arms) and all(r["rep"] == rep for r in rows)
        if prior:
            old = json.loads((prior / f"bbk{rep}.json").read_text())
        for r in rows:
            assert r["actions"] <= round(0.75 * r["capacity"])
            assert (
                0
                <= r["reserved"]
                <= r["actions"] // (5 if r["arm"].startswith("dynamic") else 10)
            )
            assert r["stored"] == 184 * 60 + 4 * r["actions"]
            assert (
                r["obs_bytes"] == 66 * (r["observations"] - r["probes"]) + r["probes"]
            )
            assert r["rank_calls"] <= r["actions"] - r["reserved"]
            if r["arm"] in ("stat", "reserve", "open_stat", "dynamic"):
                assert r["rank_calls"] == 0
            if r["arm"] in (ARMS if dynamic else ("stat", "fixed75")) and prior:
                (match,) = [
                    x
                    for x in old
                    if all(x[k] == r[k] for k in ("panel", "domain", "arm"))
                ]
                for field in (
                    "sha256",
                    "goal",
                    "hits",
                    "observations",
                    "obs_bytes",
                    "rank_calls",
                ):
                    assert match[field] == r[field]
            if dynamic:
                assert r["actions"] == round(0.75 * r["capacity"])
                if r["arm"].startswith("dynamic"):
                    assert r["examples"] > 0 and r["fit_cpu_ns"] > 0
            elif r["arm"] in ("learned", "combined"):
                assert r["fit_examples"] > 0 and r["fit_cpu_ns"] > 0
            assert r["hits"] == sum(f[0] for f in r["families"].values())
            data.append(r)
    df = pd.DataFrame(data)
    assert not df.duplicated(["domain", "panel", "rep", "arm"]).any()
    results = []
    sample = np.random.default_rng(812).integers(0, 8, (10000, 8))
    for (domain, panel), g in df.groupby(["domain", "panel"]):
        assert len(g) == 8 * len(arms) and set(g.arm) == set(arms)
        for family in ["all", *g.families.iloc[0]]:
            counts = {}
            for a in arms:
                h = g[g.arm == a].sort_values("rep")
                counts[a] = (
                    h[["hits", "goal"]].to_numpy().T
                    if family == "all"
                    else np.array([f[family] for f in h.families]).T
                )
            for a, (hits, goal) in counts.items():
                assert np.array_equal(goal, counts["fixed75"][1]) and np.all(
                    hits <= goal
                )
                if not sum(goal):
                    continue
                r = dict(
                    domain=domain,
                    panel=panel,
                    family=family,
                    arm=a,
                    hits=sum(hits),
                    goal=sum(goal),
                    recall=sum(hits) / sum(goal),
                )
                for ref in (arms if dynamic else ARMS[:2]):
                    d = hits - counts[ref][0]
                    lo, hi = np.quantile(
                        100 * d[sample].sum(1) / goal[sample].sum(1), [0.025, 0.975]
                    )
                    r.update(
                        {
                            ref + "_pp": 100 * sum(d) / sum(goal),
                            ref + "_low": lo,
                            ref + "_high": hi,
                        }
                    )
                results.append(r)
    pd.DataFrame(results).to_csv(root / "bbk_recall.csv", index=False)
    fields = [
        "hits",
        "goal",
        "rank_calls",
        "reserved",
        "actions",
        "observations",
        "obs_bytes",
        "stored",
        "allocated",
        "cpu_ns",
        "wall_ns",
    ]
    if dynamic:
        df["negative_probes"] = df.probes - df.hits
        fields.append("negative_probes")
    summary = df.groupby("arm")[fields].sum()
    summary["recall"] = summary.hits / summary.goal
    summary.to_csv(root / "bbk_costs.csv")
    df.drop(columns="families").to_csv(root / "bbk_runs.csv", index=False)
    fits = df[df.arm == ("dynamic" if dynamic else "combined")].drop_duplicates(
        ["domain", "rep"]
    )
    assert len(fits) == 16
    print(summary.to_string())
    print(
        fits[
            ["model_bytes", "examples" if dynamic else "fit_examples", "fit_cpu_ns"]
        ].sum()
    )


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("root", type=Path)
    p.add_argument("--prior", type=Path)
    p.add_argument("--dynamic", action="store_true")
    args = p.parse_args()
    audit(args.root, args.prior, args.dynamic)
