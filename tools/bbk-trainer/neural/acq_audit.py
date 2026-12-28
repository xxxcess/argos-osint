"""Check paired resource ledgers and report pooled recall with seed uncertainty."""

from pathlib import Path
import argparse, hashlib, json
import pandas as pd
import numpy as np


def audit(root, prior=None):
    records = []
    for i in range(8):
        rows = json.loads((root / f"bbk{i}.json").read_text())
        assert len(rows) == 16
        for r in rows:
            assert r["rep"] == i
            assert r["actions"] <= round(0.75 * r["capacity"])
            assert r["rank_calls"] <= r["actions"]
            assert (
                r["obs_bytes"] == 66 * (r["observations"] - r["probes"]) + r["probes"]
            )
            assert r["stored"] == 60 * 184 + 4 * r["actions"]
            assert r["hits"] <= r["probes"]
            assert sum(x[0] for x in r["families"].values()) == r["hits"]
            if r["arm"] == "fixed75":
                assert r["rank_calls"] == r["actions"] == round(0.75 * r["capacity"])
                if prior:
                    previous = json.loads((prior / f"bbk{i}.json").read_text())
                    (old,) = [
                        p
                        for p in previous
                        if p["arm"] == "shared"
                        and p["panel"] == r["panel"]
                        and p["domain"] == r["domain"]
                        and p["pct"] == 75
                    ]
                    assert (
                        hashlib.sha256(bytes.fromhex(old["payload"])).hexdigest()
                        == r["sha256"]
                    )
                    for k in ("goal", "hits", "observations", "obs_bytes", "probes"):
                        assert old[k] == r[k]
            elif r["arm"] == "stat":
                assert r["rank_calls"] == 0
            else:
                assert 0 < r["rank_calls"] < r["actions"]
            records.append(r)
    df = pd.DataFrame(records)
    output = []
    for (domain, panel), g in df.groupby(["domain", "panel"]):
        base = g[g.arm == "fixed75"].sort_values("rep")
        assert set(g.arm) == {"fixed75", "stat", "hybrid", "priced"}
        for arm, h in g.groupby("arm"):
            h = h.sort_values("rep")
            assert list(h.rep) == list(range(8)) and list(h.goal) == list(base.goal)
            for family in ["all", *base.families.iloc[0]]:

                def read(frame):
                    if family == "all":
                        return frame[["hits", "goal"]].to_numpy().T
                    return np.array([f[family] for f in frame.families]).T

                hits, goal = read(h)
                baseline, check = read(base)
                assert np.array_equal(check, goal) and np.all(hits <= goal)
                if not sum(goal):
                    continue
                sample = np.random.default_rng(226).integers(0, 8, (10000, 8))
                lo, hi = np.quantile(
                    100 * (hits - baseline)[sample].sum(1) / goal[sample].sum(1),
                    [0.025, 0.975],
                )
                row = dict(
                    domain=domain,
                    panel=panel,
                    arm=arm,
                    family=family,
                    hits=sum(hits),
                    goal=sum(goal),
                    recall=100 * sum(hits) / sum(goal),
                    delta_pp=100 * sum(hits - baseline) / sum(goal),
                    low=lo,
                    high=hi,
                )
                if family == "all":
                    row.update(
                        cpu_ms=h.cpu_ns.mean() / 1e6,
                        cpu_saved=100 * (1 - h.cpu_ns.sum() / base.cpu_ns.sum()),
                        calls=h.rank_calls.mean(),
                        reads=h.observations.mean(),
                        input_bytes=h.obs_bytes.mean(),
                        stored=h.stored.mean(),
                        allocated=h.allocated.mean(),
                        actions=h.actions.mean(),
                    )
                output.append(row)
    pd.DataFrame(output).to_csv(
        root / "comparison.csv", index=False, float_format="%.4f"
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("root", type=Path)
    parser.add_argument("--prior", type=Path)
    args = parser.parse_args()
    audit(args.root, args.prior)
