"""Fit a compact review-only policy. Export data, never executable checkpoints."""
import argparse
from dataclasses import asdict
import hashlib
import json
import os
from pathlib import Path
import re

import torch
from torch import nn

from ranking import Ranked, fit_rank, select_rank
from evaluate import control, evaluate, families, paired, summarize
from panels import BUDGET, FEATURES, OUTPUTS, TOOLS, workstation, vigil

SEEDS = (31, 47, 71, 89, 103)
STEPS = 300
BATCH = 512
LR = .01
ABI = dict(schema=1, features=FEATURES, outputs=OUTPUTS)


def encode(value):
    return json.dumps(value, allow_nan=False, sort_keys=True, separators=(",", ":")).encode()


def digest(data):
    return hashlib.sha256(data).hexdigest()


def write(root, path, value):
    data = encode(value)
    with (root / path).open("xb") as handle:
        handle.write(data)
    return dict(path=path, sha256=digest(data), size=len(data))


def inputs(panels):
    return torch.tensor([c.inputs for p in panels for c in p.checks], dtype=torch.float32)


def labels(panels):
    rows = []
    for panel in panels:
        done = not any(c.useful for c in panel.checks)
        for c in panel.checks:
            rows.append([c.useful, done and not c.wait, done and c.wait, *c.recipes])
    return torch.tensor(rows, dtype=torch.float32)


def fit(x, y, seed, excluded):
    torch.manual_seed(seed)
    model = nn.Sequential(nn.Linear(8, 16), nn.ReLU(), nn.Linear(16, 7))
    optimizer = torch.optim.Adam(model.parameters(), lr=LR)
    mask = torch.ones(8)
    for field in excluded:
        mask[FEATURES.index(field)] = 0
    for _ in range(STEPS):
        batch = torch.randint(len(x), (BATCH,))
        optimizer.zero_grad()
        loss = nn.functional.binary_cross_entropy_with_logits(model(x[batch] * mask), y[batch])
        loss.backward()
        optimizer.step()
    with torch.no_grad():
        model[0].weight.mul_(mask)
    return model.eval()


def tensor_export(domain, model, margin=-1., per_work=False):
    rank = None
    if isinstance(model, Ranked):
        rank = dict(weights=model.rank.weight[0].tolist(), bias=model.rank.bias.item())
        model = model.base
    return dict(ABI, domain=domain, per_work=per_work, margin=margin, rank=rank, w1=model[0].weight.tolist(), b1=model[0].bias.tolist(),
                w2=model[2].weight.tolist(), b2=model[2].bias.tolist())


def vectors(model, x):
    cases = torch.cat((torch.zeros(1, 8), torch.ones(1, 8), torch.eye(8), x[:16]))
    return [dict(inputs=i, outputs=o) for i, o in zip(cases.tolist(), model(cases).tolist())]


def run(root, domain, generate, folder):
    (root / domain).mkdir()
    data = {key: [] for key in ("train", "calibration", "holdout")}
    for split, panel in generate(2400):
        data[split].append(panel)
    train, calibration, holdout = data.values()
    x, y = inputs(train), labels(train)
    xc, xt = inputs(calibration), inputs(holdout)
    arms = {}
    finalists = []
    for label, excluded in (("full", ()), ("no_link", ("relationship",)),
                            ("no_memory", ("history", "temporal"))):
        for seed in SEEDS:
            name = f"{label}-{seed}"
            model = fit(x, y, seed, excluded)
            result = summarize(evaluate(calibration, model(xc).tolist()))
            arms[name] = {"calibration": result}
            finalists.append((name, model))
    # Freeze seed choice before looking at holdout. Ablations cannot replace the candidate.
    selected = max((name for name, _ in finalists if name.startswith("full-")),
                   key=lambda name: arms[name]["calibration"]["hits_per_budget"])
    selected_model = dict(finalists)[selected]
    rank, calibration_scores = fit_rank(x, y, xc, labels(calibration))
    base = selected_model
    selected_model, margin, ranking = select_rank(base, rank, calibration, xc)
    ranking["scaling"] = calibration_scores
    for name, candidate in (("shared", base), ("independent", Ranked(base, rank)),
                            ("per_work", Ranked(base, rank))):
        ranking[name] = summarize(evaluate(holdout, candidate(xt).tolist(),
                                          per_work=name == "per_work", margin=ranking["calibration"][name]["margin"]))
    per_work = ranking["selected"] == "per_work"
    logits = selected_model(xt).tolist()
    unguarded = evaluate(holdout, logits, per_work=per_work)
    budget_only = evaluate(holdout, logits, per_work=per_work, margin=-1.)
    selected_rows = evaluate(holdout, logits, per_work=per_work, margin=margin)
    guard = dict(margin=margin, selected_on="calibration", holdout=summarize(selected_rows),
                 by_family=families(holdout, selected_rows), versus_raw=paired(selected_rows, unguarded),
                 budget_only=summarize(budget_only), versus_budget=paired(selected_rows, budget_only))
    for name, model in finalists:
        rows = evaluate(holdout, model(xt).tolist())
        arms[name]["holdout"] = summarize(rows)
        arms[name]["by_family"] = families(holdout, rows)
    comparisons = {}
    for baseline in ("sweep", "cue", "adaptive"):
        rows = evaluate(holdout, control(holdout, baseline))
        comparisons[baseline] = dict(holdout=summarize(rows), by_family=families(holdout, rows),
                                     paired=paired(selected_rows, rows))
    splits = {k: dict(episodes=len(p), sha256=digest(encode([asdict(v) for v in p])))
              for k, p in data.items()}
    blockers = ["synthetic training and previously exposed regression only", "incumbent parity and comparison pending",
                "expert recipe labels and native review pending", "device budgets unverified",
                "release signature and native parity pending"]
    if any(c["paired"]["ci95"][0] <= 0 for c in comparisons.values()):
        blockers.append("paired lower bound did not beat all controls")
    report = dict(domain=domain, qualified=False, blockers=blockers, selected=selected,
                  arms=arms, ranking=ranking, stopping_guard=guard, controls=comparisons, budget=BUDGET, splits=splits,
                  generator_sha256=digest((TOOLS / folder / "scenarios.py").read_bytes()),
                  license="Apache-2.0", seeds=SEEDS, steps=STEPS, batch=BATCH, lr=LR,
                  architecture="8-16-ReLU-7/f32", optimizer="Adam", torch=torch.__version__,
                  binary_logit_cutoff=0., decision_thresholds_calibrated=False)
    if domain == "workstation":
        # Evaluation only. Freeze all selection decisions before opening any real tables.
        from regression import snapshots

        real, sources = zip(*snapshots())
        report["public_regression"] = dict(
            sources=sources,
            candidate=families(real, evaluate(real, selected_model(inputs(real)).tolist(), per_work=per_work, margin=margin)),
            controls={name: families(real, evaluate(real, control(real, name)))
                      for name in comparisons},
        )
    return dict(domain=domain, qualified=False, fallback="deterministic",
                abi_sha256=digest(encode(ABI)),
                model=write(root, f"{domain}/model.json", tensor_export(domain, selected_model, margin, per_work)),
                vectors=write(root, f"{domain}/vectors.json", vectors(selected_model, xt)),
                report=write(root, f"{domain}/report.json", report))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--source", required=True)
    parser.add_argument("--require-qualified", action="store_true")
    args = parser.parse_args()
    if not re.fullmatch("[0-9a-f]{40}", args.source):
        parser.error("expected full lowercase source SHA")
    args.output.mkdir(parents=True, exist_ok=True)
    if any(args.output.iterdir()):
        parser.error("output must be empty")
    torch.set_num_threads(1)
    torch.use_deterministic_algorithms(True)
    components = [run(args.output, "workstation", workstation, "dataset-scenarios"),
                  run(args.output, "vigil", vigil, "watch-trainer")]
    manifest = dict(schema=1, source=args.source, run=os.getenv("GITHUB_RUN_ID", "local"),
                    qualified=False, components=components)
    print(write(args.output, "manifest.json", manifest))
    if args.require_qualified and not manifest["qualified"]:
        raise SystemExit("Release blocked. Inspect each domain report for missing evidence.")


if __name__ == "__main__":
    main()
