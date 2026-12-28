"""Aggregate by fit. All panels within each fit stay paired."""
import itertools
import json
from pathlib import Path
import sys

import numpy as np

SEEDS = (31, 47, 59, 71, 89)


def interval(values):
    if len(values) != len(SEEDS):
        raise ValueError("incomplete fits")
    sample = np.array(list(itertools.product(values, repeat=len(values)))).mean(1)
    return dict(mean=np.mean(values), low=np.quantile(sample, .025),
                high=np.quantile(sample, .975), fits=values)


def summarize(folder, task):
    def get(prefix):
        batch = [json.loads((folder/f"{prefix}{task}-{s}.json").read_text()) for s in SEEDS]
        assert tuple(r["seed"] for r in batch) == SEEDS
        return batch

    probe, code, gate = map(get, ("", "code-", "gate-"))
    metric = "type_macro_f1" if task == "vigil" else "f1"
    fast = get("fast-") if task == "vigil" else []
    for cohort in [gate]+([fast] if fast else []):
        for pair, original in zip(cohort, probe):
            assert pair["fingerprint"] == original["fingerprint"]
            assert len({tuple(p["cohort"] for p in a["panels"]) for a in pair["arms"].values()}) == 1
    def avg(arm):
        return {k: np.mean([row[k] for row in arm["panels"]]) for k in arm["panels"][0]
                if k not in ("cohort", "seed") and arm["panels"][0][k] is not None}

    def rows(batch):
        out = {}
        for name in batch[0]["arms"]:
            arms = [r["arms"][name] for r in batch]
            metrics = [dict(**avg(a), **{k: a[k] for k in (
                "activation_rate", "cpu_mean_ms", "cpu_p50_ms", "cpu_p95_ms")}) for a in arms]
            out[name] = {k: np.mean([v[k] for v in metrics]) for k in metrics[0]}
            out[name]["vs_selective"] = interval([v[metric]-avg(r["arms"]["selective"])[metric]
                                                 for r, v in zip(batch, metrics)])
            if name in batch[0].get("details", {}):
                out[name]["capture"] = np.mean([r["details"][name]["capture"] for r in batch])
        return out
    metrics = {}
    for name in probe[0]["metrics"]:
        records = [r["metrics"][name] for r in probe]
        metrics[name] = dict(reconstruction=np.mean([r["reconstruction"] for r in records]),
                             **{k: np.mean([r[k]["macro_f1"] for r in records]) for k in ("phase", "next")})
    delta = interval([r["metrics"]["signals"]["phase"]["macro_f1"] -
                      r["metrics"]["pca6"]["phase"]["macro_f1"] for r in probe])
    sig = {d: {k: np.mean([r["signatures"][d][k]["macro_f1"] for r in code])
               for k in ("phase", "future")} for d in code[0]["signatures"]}
    exp = {n: np.mean([r["experience"][n]["macro_f1"] for r in code]) for n in code[0]["experience"]}
    result = dict(decisions=sum(r["n_test"] for r in probe), metrics=metrics, signals_vs_pca6=delta,
                  signatures=sig, experience=exp, gates=rows(gate))
    if fast:
        result["confirmation"] = rows(fast)
        result["audit"] = {k: sum(p[k] for r in fast for p in r["audit"])
                           for k in ("active_steps", "graph_steps", "different", "omitted_alerts", "extra_alerts")}
    return result


if __name__ == "__main__":
    out = Path(sys.argv[1])
    results = {t: summarize(out, t) for t in ("workstation", "vigil")}
    (out/"summary.json").write_text(json.dumps(results, allow_nan=False, indent=2)+"\n")
