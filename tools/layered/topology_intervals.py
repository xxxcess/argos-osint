"""Bootstrap complete confirmation episodes within fit and panel, conditional on the fits."""
import argparse
from collections import Counter
import gzip
import json
from pathlib import Path

import numpy as np

FIXED = ("parallel", "disconnected", "nearest")


def describe(path):
    with gzip.open(path/"episodes.jsonl.gz", "rt") as f:
        rows = [json.loads(r) for r in f]
    if len(set(r["scenario"] for r in rows)) != len(rows) or len(rows) != 3456:
        raise ValueError("incomplete confirmation")
    for r in rows:
        for name in ("opening", "transferred"):
            m = r["arms"][name]
            if m["route"] not in FIXED or m["receipts"] != r["arms"][m["route"]]["receipts"]:
                raise ValueError("opening replay mismatch")
    out = {}
    for d in ("kingdoms", "infil"):
        subset = [r for r in rows if r["panel"].startswith(d+"_")]
        blocks = sorted({(r["seed"], r["panel"]) for r in subset})
        grouped = [[r["arms"] for r in subset if (r["seed"], r["panel"]) == k] for k in blocks]
        if len(grouped) != 6 or any(len(g) != 288 for g in grouped):
            raise ValueError("seed or panel mismatch")
        values = {a: np.array([[r[a]["utility"] for r in g] for g in grouped])
                  for a in grouped[0][0]}
        varied = np.ptp([values[a] for a in FIXED], axis=0) > 1.e-9
        info = dict(episodes=len(subset), varied=int(varied.sum()), comparisons={},
                    choices=Counter(r["arms"]["opening"]["route"] for r in subset))
        rng = np.random.default_rng(6271)
        for name in ("opening", "transferred"):
            for ref in (*FIXED, "learned", "selective"):
                delta = values[name]-values[ref]
                boot = sum(g[rng.integers(0, len(g), size=(4000, len(g)))].mean(1)
                           for g in delta)/len(grouped)
                info["comparisons"][name+"-"+ref] = dict(
                    delta=delta.mean(), paired_95=np.percentile(boot, [2.5, 97.5]).tolist(),
                    fits=delta.reshape(3, -1).mean(1).tolist())
        out[d] = info
    return out


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("confirmation", type=Path)
    path = parser.parse_args().confirmation
    (path/"intervals.json").write_text(json.dumps(describe(path), indent=2, allow_nan=False)+"\n")
