"""Offline, paired, conditional same-key neighborhoods for BBK's two research labs."""
import argparse
import gzip
import json
from pathlib import Path
import time

import numpy as np
import torch
from torch.nn import functional as F

import labs
from parallel_labs import Parallel, fingerprint, fit_local

ARMS = ("selective", "parallel", "disconnected", "nearest", "learned")


def geometry(x, adjacency):
    """All leading dimensions are independent. Each row is a receiving node."""
    cues = x[..., :8]
    distance = (cues.unsqueeze(-2) - cues.unsqueeze(-3)).square().sum(-1)
    distance = distance.masked_fill(~adjacency, torch.inf)
    best, idx = distance.min(-1)
    nearest = torch.zeros_like(adjacency).scatter_(-1, idx.unsqueeze(-1), True) & adjacency
    degree = adjacency.sum(-1)
    mean = (adjacency.float() @ cues) / degree.unsqueeze(-1).clamp_min(1)
    features = torch.cat((torch.ones_like(x[..., :1]), x[..., :14],
                          degree.float().unsqueeze(-1) / labs.WAIT,
                          best.masked_fill(~degree.bool(), 0).unsqueeze(-1),
                          (mean - cues).abs()), -1)
    return degree, nearest, features


@torch.no_grad()
def fit_selector(scenarios, model, seed):
    """Use a dedicated train-only fold. The classifier and planner stay frozen."""
    x, legal, adj, prev, target, *_ = labs.collect(scenarios, seed)
    degree, nearest, features = geometry(x, adj)
    losses = []
    for edges in (adj, torch.zeros_like(adj), nearest):
        _, z, _ = model.perceive(x, legal, edges, prev)
        losses.append(F.binary_cross_entropy_with_logits(z, target, reduction="none"))
    columns = []
    for alternative, loss in enumerate(losses[1:]):
        mask = legal & (degree > alternative)
        design = features[mask].double()
        delta = (losses[0] - loss)[mask].double()
        if not len(design):
            raise ValueError("missing selector training rows")
        penalty = 2 * torch.eye(design.shape[-1], dtype=torch.float64)
        penalty[0, 0] = 0
        columns.append(torch.linalg.solve(design.T @ design + penalty, design.T @ delta))
    return torch.stack(columns, dim=-1).float()


def select(x, adjacency, weights):
    degree, nearest, features = geometry(x, adjacency)
    gain = features @ weights
    gain[..., 0].masked_fill_(degree == 0, -torch.inf)
    gain[..., 1].masked_fill_(degree < 2, -torch.inf)
    choice = torch.cat((torch.zeros_like(gain[..., :1]), gain), -1).argmax(-1)
    selected = torch.where(choice.unsqueeze(-1) == 2, nearest, adjacency)
    return selected & (choice.unsqueeze(-1) != 1), choice, degree > 0


class Conditional(Parallel):
    def __init__(self, base, local, arm, selector):
        super().__init__(base, local, "parallel")
        if arm not in ("disconnected", "nearest", "learned"):
            raise ValueError("unknown topology")
        self.topology, self.selector = arm, selector
        self.usage = np.zeros(3, dtype=np.int64)

    @torch.no_grad()
    def perceive(self, x, legal, adjacency, previous, state=None):
        if self.topology == "disconnected":
            edges = torch.zeros_like(adjacency)
        elif self.topology == "nearest":
            edges = geometry(x, adjacency)[1]
        else:
            edges, picked, eligible = select(x, adjacency, self.selector)
            self.usage += np.bincount(picked[eligible].numpy(), minlength=3)
        return super().perceive(x, legal, edges, previous, state)


def evaluate(test, model, local, router, selector):
    policies = {"selective": model, "parallel": Parallel(model, local, "parallel")}
    policies.update({a: Conditional(model, local, a, selector) for a in ARMS[2:]})
    rows = {a: [] for a in ARMS}
    for j, s in enumerate(test):
        start = j % len(ARMS)
        for arm in ARMS[start:] + ARMS[:start]:
            before = time.process_time_ns()
            row = labs.run(s, "selective", policies[arm], None, router)
            row["episode_cpu_ms"] = (time.process_time_ns() - before) / 1e6
            rows[arm].append(row)
    return rows, dict(zip(ARMS[1:4], policies["learned"].usage.tolist(), strict=True))


def summary(rows):
    decisions = [v for row in rows for v in row["latency"]]
    end_to_end = [row["episode_cpu_ms"] for row in rows]
    return dict(labs.summarize(rows),
                p50_decision_cpu_ms=float(np.percentile(decisions, 50)),
                p50_end_to_end_cpu_ms=float(np.percentile(end_to_end, 50)),
                p95_end_to_end_cpu_ms=float(np.percentile(end_to_end, 95)))


def experiment(output):
    torch.set_num_threads(1)
    output.mkdir(exist_ok=True, parents=True)
    report = dict(torch=str(torch.__version__), numpy=np.__version__, fits=[],
                  panels={}, paired={}, families={})
    blocks = [[labs.cases("train", seed, 64), labs.cases("train", seed+100, 16),
               labs.cases("train", seed+900, 64), labs.cases("heldout", seed+1000, 48),
               labs.cases("heldout", seed+1100, 48, shifted=True)] for seed in labs.SEEDS]
    old = [labs.cases("heldout", s+n, 48, shifted=n in (300, 600, 800))
           for s in labs.SEEDS for n in range(200, 900, 100)]
    audit = labs.assert_disjoint(*(p for b in blocks for p in b), *old)
    pooled = {}
    with gzip.open(output / "episodes.jsonl.gz", "wt") as stream:
        for i, (seed, block) in enumerate(zip(labs.SEEDS, blocks, strict=True)):
            for domain in labs.DOMAINS:
                train, cal, fold, plain, shifted = (
                    [s for s in p if s.domain == domain] for p in block)
                model = labs.fit(train, seed)
                router = labs.fit_router(model, cal)
                base_hash = fingerprint(model)
                local = fit_local(train, model, seed)
                selector = fit_selector(fold, model, seed+900)
                entry = dict(seed=seed, domain=domain, base_hash=base_hash,
                             local_hash=fingerprint(local), router=router.tolist(),
                             selector=selector.tolist(),
                             populations=[p["content_sha256"] for p in audit[i*5:i*5+5]],
                             panels={})
                for panel, test in (("fresh", plain), ("degraded", shifted)):
                    key = f"{domain}_{panel}"
                    rows, usage = evaluate(test, model, local, router, selector)
                    entry["panels"][key] = dict(
                        recipient_rows=usage, arms={a: summary(v) for a, v in rows.items()})
                    for j, s in enumerate(test):
                        record = dict(scenario=s.scenario_id, family=s.family, seed=seed, panel=key,
                                      arms={a: v[j] for a, v in rows.items()})
                        stream.write(json.dumps(record, allow_nan=False) + "\n")
                    for arm, values in rows.items():
                        for row, s in zip(values, test, strict=True):
                            row["family"] = s.family
                        pooled.setdefault(key, {}).setdefault(arm, []).extend(values)
                    print(seed, key, "complete", flush=True)
                if fingerprint(model) != base_hash:
                    raise AssertionError("baseline weight change")
                report["fits"].append(entry)
    for key, rows in pooled.items():
        report["panels"][key] = {a: summary(v) for a, v in rows.items()}
        report["paired"][key] = labs.compare(rows, "learned")
        report["families"][key] = {
            f: {a: summary([r for r in v if r["family"] == f]) for a, v in rows.items()}
            for f in sorted({r["family"] for r in rows["learned"]})}
    (output / "summary.json").write_text(json.dumps(report, indent=2, allow_nan=False) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    experiment(parser.parse_args().output)
