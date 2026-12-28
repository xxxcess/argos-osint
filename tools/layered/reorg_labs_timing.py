"""Matched CPU timing without per-step replay traces. Check receipt parity."""
import argparse
import json
from pathlib import Path

import numpy as np
import torch

import labs
from reorg_labs import DYNAMIC, PANELS, Conditional, Parallel, fingerprint, fit_local, measure, restore, summary


def time_policies(output, cache):
    torch.set_num_threads(1)
    saved = json.loads((output/"summary.json").read_text())
    results = {d: {a: [] for a in DYNAMIC} for d in labs.DOMAINS}
    for fit in saved["fits"]:
        d, seed = fit["domain"], fit["seed"]
        train, cal = ([s for s in labs.cases("train", seed+n, size) if s.domain == d]
                      for n, size in ((0, 64), (100, 16)))
        base, router = restore(seed, d, train, cal, cache)
        local = fit_local(train, base, seed)
        if fingerprint(base) != fit["base_hash"] or fingerprint(local) != fit["local_hash"]:
            raise ValueError("changed model")
        actors = dict(parallel=Parallel(base, local, "parallel"))
        for a in ("nearest", "disconnected"):
            actors[a] = Conditional(base, local, a, None)
        opening = np.array(fit["opening"])
        weights = {}
        for key, data in fit["training"].items():
            a, b = key.split("_")
            weights[a, b] = np.array(data["coefficients"])
            weights[b, a] = -weights[a, b]
        for n, _ in PANELS:
            panel = labs.cases("heldout", seed+n, 20, shifted=n == 2500)
            for j, s in enumerate(s for s in panel if s.domain == d):
                k = j % len(DYNAMIC)
                for a in DYNAMIC[k:] + DYNAMIC[:k]:
                    results[d][a].append(measure(s, a, actors, router, opening, weights, record=False))
        print(d, seed, flush=True)
    timing = {}
    for d, arms in results.items():
        timing[d] = {a: summary(rows) for a, rows in arms.items()}
        for a in DYNAMIC:
            if timing[d][a]["receipts_sha256"] != saved["panels"][d][a]["receipts_sha256"]:
                raise ValueError("receipt drift")
    (output/"timing.json").write_text(json.dumps(timing, indent=2, allow_nan=False)+"\n")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("output", type=Path)
    p.add_argument("--cache", type=Path)
    args = p.parse_args()
    time_policies(args.output, args.cache)
