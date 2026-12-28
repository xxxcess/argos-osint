"""Measure intervention quality and uncertainty of paired evaluation effects."""
import argparse
import gzip
import json
from pathlib import Path

import numpy as np
import torch

import cognition_labs as cog
import labs
from parallel_labs import fingerprint
from topology_labs_transfer import restore


def diagnostic(output, cache):
    torch.set_num_threads(1)
    fits = json.loads((output/"gates.json").read_text())
    checks = labs.assert_disjoint(
        *(labs.cases("train", seed+n, size) for seed in labs.SEEDS
          for n, size in ((0, 64), (100, 16), (900, 64), (3000, 48), (3300, 24))),
        *(labs.cases("heldout", seed+n, 20, shifted=n == 3200)
          for seed in labs.SEEDS for n, _ in cog.PANELS))
    report = dict(populations=[c["content_sha256"] for c in checks], panels={})
    with gzip.open(output/"diagnostic.jsonl.gz", "wt") as stream:
        for domain in labs.DOMAINS:
            gain, calls = [], {arm: [] for arm in cog.ARMS}
            for seed in labs.SEEDS:
                model, router = restore(seed, domain, cog.population(seed, domain, 0, 64),
                                        cog.population(seed, domain, 100, 16), cache)
                expected, gates = cog.routers(fits, seed, domain)
                if fingerprint(model) != expected or not np.array_equal(gates["selective"], router):
                    raise ValueError("incumbent mismatch")
                for s in cog.population(seed, domain, 3300, 24):
                    for row in cog.interventions(s, model, router):
                        gain.append(row["gain"])
                        calls["direct"].append(False)
                        calls["always"].append(True)
                        for arm, weights in gates.items():
                            features = cog.descriptor(arm, row["full"], row["compact"])
                            calls[arm].append(float(weights @ features) > labs.PLANNER_PRICE)
                        row["calls"] = {a: v[-1] for a, v in calls.items()}
                        stream.write(json.dumps(row, allow_nan=False)+"\n")
                print(domain, seed, len(gain), flush=True)
            panels = report["panels"][domain] = {}
            delta = np.asarray(gain)
            for arm, selected in calls.items():
                on = np.asarray(selected)
                panels[arm] = dict(
                    states=len(gain), calls=int(on.sum()), helpful=int((delta[on] > 1e-9).sum()),
                    harmful=int((delta[on] < -1e-9).sum()), tied=int((abs(delta[on]) <= 1e-9).sum()),
                    missed=int((delta[~on] > 1e-9).sum()),
                    utility_gain_per_state=float(delta[on].sum()/len(gain)))
    (output/"diagnostic.json").write_text(json.dumps(report, indent=2, allow_nan=False)+"\n")


def intervals(output):
    """Resample paired episodes within fit, panel and family, conditional on each fit."""
    with gzip.open(output/"episodes.jsonl.gz", "rt") as stream:
        episodes = [json.loads(line) for line in stream]
    if len(episodes) != 1440 or len({r["scenario"] for r in episodes}) != 1440:
        raise ValueError("incomplete evaluation schedule")
    report = {}
    for domain in labs.DOMAINS:
        groups = {}
        for row in episodes:
            if row["panel"].startswith(domain+"_"):
                block = (row["seed"], row["panel"], row["scenario"].rsplit("-", 1)[0])
                groups.setdefault(block, []).append(row["arms"])
        if len(groups) != 36 or any(len(v) != 20 for v in groups.values()):
            raise ValueError("missing fit, panel or family")
        rng = np.random.default_rng(9642)
        # Draw each matched set of policy outcomes together.
        boot = np.zeros((4000, len(cog.ARMS)))
        observed = np.zeros(len(cog.ARMS))
        for group in groups.values():
            values = np.array([[r[a]["utility"] for a in cog.ARMS] for r in group])
            indices = rng.integers(0, len(group), size=(len(boot), len(group)))
            boot += values[indices].mean(axis=1)/len(groups)
            observed += values.mean(axis=0)/len(groups)
        report[domain] = {}
        for a, ref in (("observer", "selective"), ("observer", "change"),
                       ("observer", "snapshot"), ("refit", "selective"),
                       ("transfer", "observer")):
            i, j = cog.ARMS.index(a), cog.ARMS.index(ref)
            report[domain][a+"-"+ref] = dict(
                delta=float(observed[i]-observed[j]),
                paired_95=np.percentile(boot[:, i]-boot[:, j], [2.5, 97.5]).tolist())
    (output/"intervals.json").write_text(json.dumps(report, indent=2, allow_nan=False)+"\n")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("output", type=Path)
    p.add_argument("--cache", type=Path)
    args = p.parse_args()
    diagnostic(args.output, args.cache)
    intervals(args.output)
