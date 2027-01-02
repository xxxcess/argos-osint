"""Transfer frozen same-seed graph selectors between Kingdoms and Infil."""
import argparse
import gzip
import json
from pathlib import Path
import time

import numpy as np
import torch

import labs
from parallel_labs import fingerprint, fit_local
from topology_labs import Conditional, fit_selector, summary


def restore(seed, domain, train, cal, cache):
    if cache is None:
        model = labs.fit(train, seed)
        return model, labs.fit_router(model, cal)
    data = torch.load(cache / f"{domain}_{seed}.pt", weights_only=True, map_location="cpu")
    model = labs.Investigator().eval()
    model.load_state_dict(data["state"])
    return model, np.asarray(data["router"])


def transfer(output, cache=None):
    torch.set_num_threads(1)
    output.mkdir(exist_ok=True, parents=True)
    pooled = {}
    fits = []
    with gzip.open(output / "episodes.jsonl.gz", "wt") as stream:
        for seed in labs.SEEDS:
            trained = {}
            for domain in labs.DOMAINS:
                train, cal, fold = (
                    [s for s in labs.cases("train", seed + offset, n) if s.domain == domain]
                    for offset, n in ((0, 64), (100, 16), (900, 64)))
                model, router = restore(seed, domain, train, cal, cache)
                trained[domain] = (model, router, fit_local(train, model, seed),
                                   fit_selector(fold, model, seed + 900))
            for target in labs.DOMAINS:
                source = next(d for d in labs.DOMAINS if d != target)
                model, router, local, _ = trained[target]
                selector = trained[source][-1]
                entry = dict(target=target, source=source, seed=seed, selector=selector.tolist(),
                             base_hash=fingerprint(model), router=router.tolist(),
                             local_hash=fingerprint(local), panels={})
                for panel, offset in (("fresh", 1000), ("degraded", 1100)):
                    key = f"{target}_{panel}"
                    actor = Conditional(model, local, "learned", selector)
                    rows = []
                    for s in labs.cases("heldout", seed + offset, 48, shifted=offset == 1100):
                        if s.domain != target:
                            continue
                        before = time.process_time_ns()
                        row = labs.run(s, "selective", actor, None, router)
                        row["episode_cpu_ms"] = (time.process_time_ns() - before) / 1e6
                        rows.append(row)
                        record = dict(scenario=s.scenario_id, seed=seed, panel=key, source=source,
                                      arm=row)
                        stream.write(json.dumps(record, allow_nan=False) + "\n")
                    entry["panels"][key] = dict(summary(rows), recipient_rows=actor.usage.tolist())
                    pooled.setdefault(key, []).extend(rows)
                    print(seed, key, "transfer complete", flush=True)
                fits.append(entry)
    report = dict(fits=fits, panels={k: summary(v) for k, v in pooled.items()})
    (output / "summary.json").write_text(json.dumps(report, indent=2, allow_nan=False) + "\n")


def compare(reference, output):
    main = json.loads((reference / "summary.json").read_text())
    new = json.loads((output / "summary.json").read_text())
    existing = {(r["domain"], r["seed"]): r for r in main["fits"]}
    if len(existing) != 6 or len(new["fits"]) != 6:
        raise ValueError("expected all six fits")
    for row in new["fits"]:
        src = existing[row["source"], row["seed"]]
        dst = existing[row["target"], row["seed"]]
        if src is dst or src["selector"] != row["selector"]:
            raise ValueError("wrong source selector")
        if any(dst[k] != row[k] for k in ("base_hash", "local_hash", "router")):
            raise ValueError("target baseline mismatch")
    paired = {}
    with gzip.open(reference / "episodes.jsonl.gz", "rt") as a, gzip.open(
            output / "episodes.jsonl.gz", "rt") as b:
        for old, new_row in zip(a, b, strict=True):
            rec, trial = json.loads(old), json.loads(new_row)
            if any(rec[k] != trial[k] for k in ("scenario", "seed", "panel")):
                raise ValueError("misaligned episode")
            key = rec["panel"]
            for name, arm in {**rec["arms"], "transfer": trial["arm"]}.items():
                paired.setdefault(key, {}).setdefault(name, []).append(arm)
    if len(paired) != 4 or any(len(v["transfer"]) != 864 for v in paired.values()):
        raise ValueError("incomplete transfer")
    delta = {k: labs.compare(v, "transfer") for k, v in paired.items()}
    (output / "paired.json").write_text(json.dumps(delta, indent=2, allow_nan=False) + "\n")
    print("Verified source selectors, target fingerprints, routers and 3456 paired episodes.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--reference", type=Path, help="Verify paired results against the main run")
    parser.add_argument("--cache", type=Path, help="Optional saved lab investigator and router fits")
    args = parser.parse_args()
    if args.reference:
        compare(args.reference, args.output)
    else:
        transfer(args.output, args.cache)
