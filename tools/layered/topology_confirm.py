"""Frozen first-observation gate, evaluated online on new lab populations."""
import argparse
import gzip
import json
from pathlib import Path
from time import process_time_ns

import numpy as np
import torch

import labs
from parallel_labs import Parallel, fingerprint, fit_local
from topology_labs import Conditional, summary
from topology_labs_transfer import restore
from topology_opening import first_choice

OPTIONS = ["selective", "parallel", "nearest", "disconnected", "learned", "opening", "transferred"]


def confirm(root, cache):
    torch.set_num_threads(1)
    new = root/"confirmation"
    new.mkdir(exist_ok=True)
    gates = json.loads((root/"opening.json").read_text())
    trained = json.loads((root/"summary.json").read_text())["fits"]
    old = [labs.cases("train", s+i, n) for s in labs.SEEDS
           for i, n in ((0, 64), (100, 16), (900, 64))]
    tests = {(s, i): labs.cases("heldout", s+i, 48, shifted=i in (300, 600, 800, 1100, 1300))
             for s in labs.SEEDS for i in range(200, 1400, 100) if i != 900}
    audit = labs.assert_disjoint(*old, *tests.values())
    pooled = {}
    with gzip.open(new/"episodes.jsonl.gz", "wt") as f:
        for seed in labs.SEEDS:
            for d in labs.DOMAINS:
                train, cal = ([s for s in labs.cases("train", seed+i, n) if s.domain == d]
                              for i, n in ((0, 64), (100, 16)))
                base, router = restore(seed, d, train, cal, cache)
                local = fit_local(train, base, seed)
                ref = next(v for v in trained if v["domain"] == d and v["seed"] == seed)
                if (ref["base_hash"], ref["local_hash"], ref["router"]) != (
                        fingerprint(base), fingerprint(local), router.tolist()):
                    raise ValueError("policy mismatch")
                actors = dict(selective=base, parallel=Parallel(base, local, "parallel"))
                for a in OPTIONS[2:5]:
                    actors[a] = Conditional(base, local, a, torch.tensor(ref["selector"]))
                coefs = {a: np.array(gates[d]["fits"][f"{a}_{seed}"]["coef"]) for a in OPTIONS[5:]}
                for i, panel in ((1200, "fresh"), (1300, "degraded")):
                    key = d+"_"+panel
                    for j, s in enumerate(e for e in tests[seed, i] if e.domain == d):
                        results = {}
                        k = j % len(OPTIONS)
                        for arm in OPTIONS[k:]+OPTIONS[:k]:
                            t = process_time_ns()
                            a = arm
                            extra = 0.
                            if arm in coefs:
                                a = first_choice(s.new_episode().observe(), coefs[arm])
                                extra = (process_time_ns()-t)/1e6
                            row = labs.run(s, "selective", actors[a], None, router)
                            row.update(episode_cpu_ms=(process_time_ns()-t)/1e6, route=a)
                            row["latency"][0] += extra
                            results[arm] = row
                            for group in (key, d):
                                pooled.setdefault(group, {}).setdefault(arm, []).append(row)
                        f.write(json.dumps(dict(scenario=s.scenario_id, panel=key, seed=seed,
                                                arms=results), allow_nan=False)+"\n")
                    print(seed, key, flush=True)
    out = dict(populations=[b["content_sha256"] for b in audit], panels={}, paired={})
    for key, rows in pooled.items():
        out["panels"][key] = {a: summary(v) for a, v in rows.items()}
        out["paired"][key] = labs.compare(rows, "opening")
    (new/"results.json").write_text(json.dumps(out, indent=2, allow_nan=False)+"\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--cache", type=Path)
    args = parser.parse_args()
    confirm(args.root, args.cache)
