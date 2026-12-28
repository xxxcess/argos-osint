"""Fit a compact review-only policy. Export data, never executable checkpoints."""
import argparse
from dataclasses import asdict
import hashlib
import json
import math
import os
from pathlib import Path
import re

import torch
from torch import nn
from torch.nn import functional as F

from ranking import Ranked, fit_rank, select_rank
from evaluate import control, evaluate, families, paired, summarize
from panels import BUDGET, FEATURES, OUTPUTS, TOOLS, workstation, vigil

SEEDS = (31, 47, 71, 89, 103)
STEPS = 300
BATCH = 512
PANEL_BATCH = 64
LR = .02
LR_MIN = .001
WEIGHT_DECAY = 1e-3
SWA_LAST = 60
KNAPSACK_WORK_ALPHA = 2.0
RANK_LOSS_WEIGHT = 1.5
RECIPE_LOSS_WEIGHT = 0.5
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


def panel_tensors(panels):
    """Pack non-empty training panels into padded (P, M, ...) tensors for vectorized ranking."""
    non_empty = [p for p in panels if p.checks]
    if not non_empty:
        raise ValueError("expected at least one non-empty training panel")
    max_m = max(len(p.checks) for p in non_empty)
    count = len(non_empty)
    px = torch.zeros(count, max_m, len(FEATURES), dtype=torch.float32)
    py = torch.zeros(count, max_m, len(OUTPUTS), dtype=torch.float32)
    pvalid = torch.zeros(count, max_m, dtype=torch.bool)
    plogw = torch.zeros(count, max_m, dtype=torch.float32)
    putil = torch.zeros(count, max_m, dtype=torch.float32)
    for pi, panel in enumerate(non_empty):
        done = not any(c.useful for c in panel.checks)
        for ci, c in enumerate(panel.checks):
            px[pi, ci] = torch.tensor(c.inputs, dtype=torch.float32)
            py[pi, ci] = torch.tensor([c.useful, done and not c.wait, done and c.wait, *c.recipes],
                                      dtype=torch.float32)
            pvalid[pi, ci] = True
            work = max(1.0, float(c.work))
            plogw[pi, ci] = math.log(work)
            putil[pi, ci] = float(c.useful) / work
    return px, py, pvalid, plogw, putil


def fit(panels, seed, excluded):
    """Matched-budget 300-step AdamW + SWA with knapsack logit-offset, pairwise rank, and recipe nDCG."""
    px, py, pvalid, plogw, putil = panel_tensors(panels)
    torch.manual_seed(seed)
    model = nn.Sequential(nn.Linear(8, 16), nn.ReLU(), nn.Linear(16, 7))
    optimizer = torch.optim.AdamW(model.parameters(), lr=LR, weight_decay=WEIGHT_DECAY)
    mask = torch.ones(8)
    for field in excluded:
        mask[FEATURES.index(field)] = 0
    pxm = px * mask
    n_panels = px.size(0)
    swa_state = None
    swa_n = 0
    for step in range(1, STEPS + 1):
        lr = LR_MIN + 0.5 * (LR - LR_MIN) * (1.0 + math.cos(math.pi * step / STEPS))
        for group in optimizer.param_groups:
            group["lr"] = lr
        batch = torch.randint(n_panels, (PANEL_BATCH,))
        valid = pvalid[batch]  # (B, M)
        out = model(pxm[batch])  # (B, M, 7)
        yb = py[batch]
        logw = plogw[batch]
        util = putil[batch]

        # Logit-offset knapsack BCE: out[..., 0] + alpha*log(work) predicts P(useful),
        # so exported out[..., 0] = logit(P(useful)) - alpha*log(work) naturally orders
        # useful candidates by expected hits per unit work while keeping useless checks negative.
        v_out = out[valid]
        v_y = yb[valid]
        v_logw = logw[valid]
        rank_bce = F.binary_cross_entropy_with_logits(
            v_out[:, 0] + KNAPSACK_WORK_ALPHA * v_logw, v_y[:, 0]
        )
        stop_bce = F.binary_cross_entropy_with_logits(v_out[:, 1:3], v_y[:, 1:3])
        recipe_bce = F.binary_cross_entropy_with_logits(v_out[:, 3:7], v_y[:, 3:7])
        bce = rank_bce + stop_bce + recipe_bce

        # Vectorized within-panel cost-density pairwise ranking loss on out[..., 0].
        pair_valid = valid[:, :, None] & valid[:, None, :]
        diff_u = util[:, :, None] - util[:, None, :]
        pos_pair = pair_valid & (diff_u > 1e-6)
        diff_s = out[:, :, 0:1] - out[:, None, :, 0]
        w_pair = diff_u.clamp_min(0.0) * pos_pair.float()
        rank_loss = (w_pair * F.softplus(-diff_s)).sum() / w_pair.sum().clamp_min(1.0)

        # Vectorized within-panel recipe relevance ranking via smooth logsumexp max over valid checks.
        rec = yb[:, :, 3:7] * valid.unsqueeze(-1).float()  # (B, M, 4)
        rel = rec.sum(dim=1)  # (B, 4)
        valid_r = rel > 0.5
        masked_r = out[:, :, 3:7].masked_fill(rec < 0.5, -1e4)
        panel_r = torch.logsumexp(masked_r, dim=1)  # (B, 4)
        dr = rel[:, :, None] - rel[:, None, :]
        r_pair = (dr > 0.5) & valid_r[:, :, None] & valid_r[:, None, :]
        ds_r = panel_r[:, :, None] - panel_r[:, None, :]
        w_rec = dr.clamp_min(0.0) * r_pair.float()
        recipe_loss = (w_rec * F.softplus(-ds_r)).sum() / w_rec.sum().clamp_min(1.0)

        loss = bce + RANK_LOSS_WEIGHT * rank_loss + RECIPE_LOSS_WEIGHT * recipe_loss
        optimizer.zero_grad()
        loss.backward()
        optimizer.step()
        if SWA_LAST > 0 and step > STEPS - SWA_LAST:
            if swa_state is None:
                swa_state = {k: v.detach().clone() for k, v in model.state_dict().items()}
            else:
                for k, v in model.state_dict().items():
                    swa_state[k].add_(v.detach())
            swa_n += 1
    if swa_n > 0:
        model.load_state_dict({k: v / swa_n for k, v in swa_state.items()})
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
            model = fit(train, seed, excluded)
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
                  license="Apache-2.0", seeds=SEEDS, steps=STEPS, batch=PANEL_BATCH, lr=LR,
                  architecture="8-16-ReLU-7/f32", optimizer="AdamW+SWA", torch=torch.__version__,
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
