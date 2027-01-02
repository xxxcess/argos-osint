"""Conditional graph allocation for offline review panels. Run separately per domain."""
import argparse
import json
from math import exp
from pathlib import Path
from time import thread_time_ns

import numpy as np
import torch

from review import (BUDGET, fit_domain, panel_report, paired, should_defer, snapshots,
                    vigil, workstation)

ARMS = ("incumbent", "layered", "guarded", "selective")
PRICE = .01  # Minimum predicted improvement in review utility per panel.


def cues(x, scores):
    """Observable workload, rank contention, support and edge density."""
    ranks = sorted((s[0] for s in scores), reverse=True)
    gap = min(8., ranks[0] - ranks[1]) if len(ranks) > 1 else 8.
    n = max(1, len(x))
    return [1., len(x)/12, sum(c[4] for c in x)/6, gap/8,
            sum(rank > 0 for rank in ranks)/n, sum(c[1] for c in x)/n,
            sum(c[2] > 0 or c[3] > 0 for c in x)/n, sum(c[5] for c in x)/n,
            sum(c[6] for c in x)/n, sum(c[7] for c in x)/n]


def utility(row):
    return row["hits"] - .06 * row["work"] - .12 * (row["probes"] - row["hits"])


def replay(arm, policy, x, scores, margin, density, verify, weights=None):
    """The callback reveals only one committed check. The guard sees all legal checks."""
    if arm not in ARMS:
        raise ValueError("invalid arm")
    features = cues(x, scores) if arm == "selective" else None
    graph = arm in ("layered", "guarded")
    if arm == "selective":
        predicted = sum(w * f for w, f in zip(weights, features, strict=True))
        graph = len(x) > 1 and predicted > PRICE
    left, hits, calls = BUDGET, 0, 0
    costs = [round(r[4] * BUDGET) for r in x]
    if any(not 1 <= k <= BUDGET for k in costs):
        raise ValueError("invalid work units")
    priorities = [1. / (1. + exp(max(-80., min(80., -s[0])))) / k if density else s[0]
                  for s, k in zip(scores, costs, strict=True)]
    chosen = []
    for _ in range(BUDGET):
        legal = [i for i, cost in enumerate(costs) if i not in chosen and cost <= left]
        if not legal:
            break
        if arm != "layered" and should_defer([scores[i] for i in legal], margin, [x[i] for i in legal]):
            break
        if graph:
            if not calls:
                fields = torch.tensor([x], dtype=torch.float32)
                prior = torch.tensor([priorities], dtype=torch.float32)
                if density:
                    # Training divides by normalized cost. Match the original pack().
                    prior = (prior * BUDGET).clamp_min(1e-5).log()
                prior = prior.clamp(-8., 8.)
                h = torch.zeros(1, 16)
            mask = torch.zeros(1, len(x), dtype=torch.bool)
            mask[0, legal] = True
            logits = policy(fields, prior, mask, torch.tensor([left]), h)[0]
            calls += 1
            action = int((logits if arm == "layered" else logits[:-1]).argmax())
            if action == len(x):
                break
        else:
            action = max(legal, key=priorities.__getitem__)
        if action not in legal:
            raise ValueError("invalid check")
        left -= costs[action]
        chosen.append(action)
        hit = int(verify(action))
        hits += hit
        if graph and left:
            h = policy.memory(torch.tensor([[*x[action], hit]], dtype=torch.float32), h)
    return dict(hits=hits, work=BUDGET-left, probes=len(chosen), hits_per_budget=hits/BUDGET,
                graph_calls=calls, actions=chosen)


def score(scorer, x):
    return scorer(torch.tensor(x, dtype=torch.float32)).tolist() if x else []


@torch.inference_mode()
def fit_gate(train, scorer, policy, margin, density):
    design, gain = [], []
    for panel in train:
        x = [c.inputs for c in panel.checks]
        if len(x) < 2:
            continue
        logits = score(scorer, x)
        design.append(cues(x, logits))
        cheap, guarded = [replay(arm, policy, x, logits, margin, density,
                                 lambda i: panel.checks[i].useful)
                          for arm in ("incumbent", "guarded")]
        gain.append(utility(guarded) - utility(cheap))
    features = np.asarray(design)
    if not gain:
        raise ValueError("no training panels with competing checks")
    weights = np.linalg.solve(features.T @ features + .1 * np.eye(features.shape[1]),
                              features.T @ np.asarray(gain))
    return dict(weights=weights.tolist(), price=PRICE, eligible=len(gain),
                wins=sum(g > 0 for g in gain), losses=sum(g < 0 for g in gain))


def aggregate(rows):
    hits, probes, n = sum(r["hits"] for r in rows), sum(r["probes"] for r in rows), len(rows)
    available = sum(r["available"] for r in rows)
    p50, p95 = np.percentile([r["ms"] for r in rows], [50, 95])
    return dict(hits=hits, probes=probes, available=available, work=sum(r["work"] for r in rows),
                precision=hits/max(1, probes), recall=hits/max(1, available),
                f1=2*hits/max(1, probes+available),
                exact_session=sum(r["hits"] == r["probes"] == r["available"] for r in rows)/n,
                graph_calls=sum(r["graph_calls"] for r in rows),
                active_panels=sum(r["graph_calls"] > 0 for r in rows),
                activation_rate=sum(r["graph_calls"] > 0 for r in rows)/n,
                p50_cpu_ms=p50, p95_cpu_ms=p95, mean_cpu_ms=sum(r["ms"] for r in rows)/n)


@torch.inference_mode()
def benchmark(panels, scorer, policy, margin, density, gate, sources=False):
    rows = {arm: [] for arm in ARMS}
    breakdown = {}
    for j, panel in enumerate(panels):
        xs = [check.inputs for check in panel.checks]
        def verify(i):
            return panel.checks[i].useful
        offset = j % len(ARMS)
        for arm in ARMS[offset:] + ARMS[:offset]:
            start = thread_time_ns()
            result = replay(arm, policy, xs, score(scorer, xs), margin, density, verify, gate["weights"])
            result["ms"] = (thread_time_ns() - start) / 1e6
            result["available"] = sum(c.useful for c in panel.checks)
            rows[arm].append(result)
        routed = rows["selective"][-1]
        expected = "guarded" if routed["graph_calls"] else "incumbent"
        if routed["actions"] != rows[expected][-1]["actions"]:
            raise ValueError("routing changed check order")
        if sources:
            breakdown[panel.key] = {arm: r[-1] for arm, r in rows.items()}
    totals = {arm: aggregate(r) for arm, r in rows.items()}
    # Compare this single-panel replay to the original batched implementations.
    controls = panel_report(panels, scorer, density, margin, policy)
    for arm in ARMS[:-1]:
        if any(totals[arm][k] != controls[arm][k] for k in ("hits", "work")):
            raise ValueError(f"replay mismatch for {arm}: {totals[arm]} vs {controls[arm]}")
    return dict(n=len(panels), **totals, sources=breakdown, paired_vs_incumbent={
        arm: paired(rows[arm], rows["incumbent"]) for arm in ARMS[1:]})


def run(generate):
    groups, scorer, policy, report = fit_domain(generate)
    margin, density = report["margin"], report["ranking"] == "per_work"
    gate = fit_gate(groups["train"], scorer, policy, margin, density)
    report["gate"] = gate
    args = scorer, policy, margin, density, gate
    benchmark(groups["calibration"][:64], *args)
    report["holdout"] = benchmark(groups["holdout"], *args)
    if generate == workstation:
        frozen = list(snapshots())
        report["snapshots"] = benchmark([p for p, _ in frozen], *args, sources=True)
        report["metadata"] = {p.key: m for p, m in frozen}
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("domain", choices=["workstation", "vigil"])
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    torch.set_num_threads(1)
    report = run(workstation if args.domain == "workstation" else vigil)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, allow_nan=False, indent=2) + "\n")
