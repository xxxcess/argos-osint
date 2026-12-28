"""Paired Kingdoms/Infil test of local and associated hit estimates.

The local head sees one public candidate and the causal receipt state. The
existing Investigator supplies the group head, terminal estimate and planner.
Only visible probe logits are candidates for fusion. WAIT and STOP keep the
existing definitions, including the selective Infil stop safeguard.
"""
import argparse
import gzip
import hashlib
import json
from pathlib import Path

import numpy as np
import torch
from torch import nn
from torch.nn import functional as F

import labs
from primitives import combine

NEW = ("local", "fixed", "parallel")
CONTROLS = ("graph_gru", "layered", "selective")
ARMS = CONTROLS + NEW


def fingerprint(model):
    return hashlib.sha256(b"".join(w.detach().numpy().tobytes()
                                   for w in model.parameters())).hexdigest()


def observations(x, history):
    nodes = (x[..., :labs.WAIT, :] - .5) * 4.
    context = history.unsqueeze(-2).expand(*nodes.shape[:-1], labs.WIDTH)
    return torch.cat((nodes, context), -1)


def fit_local(train, model, seed):
    """The same public training trajectories as the frozen Investigator."""
    torch.manual_seed(seed)
    x, legal, _, prev, y, *_ = labs.collect(train, seed)
    with torch.no_grad():
        features = observations(x, model.memory(prev)[0])
    head = nn.Sequential(nn.Linear(labs.FEATURE_DIM + labs.WIDTH, labs.WIDTH),
                         nn.SiLU(), nn.Linear(labs.WIDTH, 1))
    opt = torch.optim.AdamW(head.parameters(), lr=.008)
    for _ in range(28):
        for ii in torch.randperm(len(x)).split(64):
            mask = legal[ii, :, :labs.WAIT]
            z = head(features[ii]).squeeze(-1)
            loss = F.binary_cross_entropy_with_logits(z[mask], y[ii, :, :labs.WAIT][mask])
            opt.zero_grad()
            loss.backward()
            opt.step()
    return head.eval()


class Parallel:
    """Single-decision CPU adapter. One recurrent update shared by both paths."""

    def __init__(self, base, local, arm):
        if arm not in NEW:
            raise ValueError("unknown lab fusion mode")
        self.base, self.local, self.arm = base, local, arm
        self.plan = base.plan
        self.weights = []

    @torch.no_grad()
    def perceive(self, x, legal, adjacency, previous, state=None):
        if x.shape[:2] != (1, 1):
            raise ValueError("expected one online decision")
        h, z, state = self.base.perceive(x, legal, adjacency, previous, state)
        mask = legal[..., :labs.WAIT]
        if not mask.any():
            return h, z, state
        direct = self.local(observations(x, state[-1:])).squeeze(-1)
        group = z[..., :labs.WAIT]
        if self.arm == "parallel":
            out = combine(direct.numpy(), group.numpy(), mask.numpy())
            self.weights.append(out.local_weight.item())
            scores = torch.from_numpy(out.scores)
        else:
            scores = direct if self.arm == "local" else (group + direct) * .5
        # Retain finite placeholders for the planner. It applies its own legal mask.
        z[..., :labs.WAIT] = torch.where(mask, scores, group)
        return h, z, state


def evaluate(test, model, local, router):
    adapters = {a: Parallel(model, local, a) for a in NEW}
    rows = {a: [] for a in ARMS}
    for j, s in enumerate(test):
        # Cycle the first arm to limit ordering bias in decision CPU timing.
        start = j % len(ARMS)
        for a in ARMS[start:] + ARMS[:start]:
            policy = "selective" if a in NEW else a
            row = labs.run(s, policy, adapters.get(a, model), None, router)
            rows[a].append(row)
    w = adapters["parallel"].weights
    return rows, dict(decisions_with_probes=len(w), mean_local_weight=float(np.mean(w)))


def experiment(output):
    torch.set_num_threads(1)
    output.mkdir(exist_ok=True, parents=True)
    report = dict(torch=str(torch.__version__), numpy=np.__version__, fits=[],
                  panels={}, paired={}, families={})
    blocks = [[labs.cases("train", seed, 64), labs.cases("train", seed+100, 16),
               labs.cases("heldout", seed+700, 48),
               labs.cases("heldout", seed+800, 48, shifted=True)] for seed in labs.SEEDS]
    audit = labs.assert_disjoint(*(p for b in blocks for p in b))
    pooled = {}
    with gzip.open(output / "episodes.jsonl.gz", "wt") as stream:
        for i, (seed, block) in enumerate(zip(labs.SEEDS, blocks, strict=True)):
            for domain in labs.DOMAINS:
                train, cal, plain, shifted = ([s for s in p if s.domain == domain] for p in block)
                model = labs.fit(train, seed)
                router = labs.fit_router(model, cal)
                base_hash = fingerprint(model)
                local = fit_local(train, model, seed)
                entry = dict(seed=seed, domain=domain, base_hash=base_hash,
                             local_hash=fingerprint(local), router=router.tolist(),
                             local_parameters=sum(w.numel() for w in local.parameters()),
                             populations=[p["content_sha256"] for p in audit[i*4:i*4+4]],
                             panels={})
                for panel, test in (("fresh", plain), ("degraded", shifted)):
                    key = f"{domain}_{panel}"
                    rows, attention = evaluate(test, model, local, router)
                    entry["panels"][key] = dict(attention=attention,
                                                arms={a: labs.summarize(v) for a, v in rows.items()})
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
        report["panels"][key] = {a: labs.summarize(v) for a, v in rows.items()}
        report["paired"][key] = labs.compare(rows, "parallel")
        report["families"][key] = {
            f: {a: labs.summarize([r for r in v if r["family"] == f])
                for a, v in rows.items()}
            for f in sorted({r["family"] for r in rows["parallel"]})}
    (output / "summary.json").write_text(json.dumps(report, indent=2, allow_nan=False) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    experiment(parser.parse_args().output)
