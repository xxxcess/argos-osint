"""Require matching baseline receipts before reporting the persistence test."""

from pathlib import Path
import sys
import pandas as pd


def verify(root):
    panels = []
    for r in range(8):
        original = pd.read_csv(root / f"bbk{r}.csv")
        rerun = pd.read_csv(root / f"persistence{r}.csv")
        a = original.query("domain=='infil' and panel=='fresh' and arm=='shared'")
        b = rerun.query("panel=='check'")
        columns = [
            "rep",
            "case",
            "budget",
            "targets",
            "hits",
            "probes",
            "pool_actions",
            "pool_rank_calls",
            "pool_screen_scores",
        ]
        assert len(a) == len(b) == 420
        pd.testing.assert_frame_equal(
            a[columns].reset_index(drop=True), b[columns].reset_index(drop=True)
        )
        panels.append(rerun.query("panel!='check'"))
    data = pd.concat(panels)
    assert len(data) == 8 * 2 * 3 * 7 * 60
    assert data.groupby(["case", "budget"]).arm.nunique().eq(3).all()
    assert data.groupby(["case", "budget"]).pool_rank_calls.nunique().eq(1).all()
    assert data.query("budget==100").groupby("case").hits.nunique().eq(1).all()
    for suffix, cols in [("overall", []), ("families", ["family"])]:
        z = data.groupby(["panel", "budget", "arm"] + cols)[
            ["hits", "targets", "probes"]
        ].sum()
        z["recall"] = z.hits / z.targets
        z.to_csv(root / f"persistence-{suffix}.csv")
    print("Eight matching reruns and 960 independent Infil cases verified.")


if __name__ == "__main__":
    verify(Path(sys.argv[1]))
