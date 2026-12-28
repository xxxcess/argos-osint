"""Second benchmark: add a learned allocation policy to the existing review scorer."""
import argparse
from dataclasses import asdict
import json
from pathlib import Path
import sys

import torch
from torch import nn
from torch.distributions import Categorical

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "adaptive"))
import train as reference
from panels import BUDGET, workstation, vigil
from evaluate import paired, summarize, evaluate, should_defer
from ranking import fit_rank, select_rank
from regression import snapshots


def incumbent(train, calibration):
    """Mirror adaptive/train.py selection, including cost and deferral controls."""
    xc = reference.inputs(calibration)
    models = {s: reference.fit(train, s, ()) for s in reference.SEEDS}
    seed = max(models, key=lambda s: summarize(evaluate(
        calibration, models[s](xc).tolist()))["hits_per_budget"])
    rank, _ = fit_rank(reference.inputs(train), reference.labels(train),
                       xc, reference.labels(calibration))
    scorer, margin, ranking = select_rank(models[seed], rank, calibration, xc)
    return scorer.requires_grad_(False), margin, ranking["selected"], seed


class Allocator(nn.Module):
    """Use observed cues, shared check types and the last verified result."""
    def __init__(self):
        super().__init__()
        self.hidden = nn.Linear(10, 16)
        self.message = nn.Linear(16, 16)
        self.memory = nn.GRUCell(9, 16)
        self.residual = nn.Sequential(nn.Linear(33, 16), nn.Tanh(), nn.Linear(16, 1))
        self.stop = nn.Linear(16, 1)

    def forward(self, x, prior, legal, left, h):
        z = torch.tanh(self.hidden(torch.cat((x, prior[..., None], legal.float()[..., None]), -1)))
        keys = x[..., 5:7]
        edge = (keys @ keys.transpose(1, 2) > 0) & legal[:, None, :]
        edge = edge & ~torch.eye(x.size(1), dtype=torch.bool)
        neigh = edge.float() / edge.sum(-1, keepdim=True).clamp_min(1)
        z = z + neigh @ self.message(z)
        inputs = torch.cat((z, h[:, None].expand_as(z), left[:, None, None].expand_as(prior[..., None])/BUDGET), -1)
        rank = prior + self.residual(inputs).squeeze(-1)
        stop = self.stop(h) - 2.
        return torch.cat((rank.masked_fill(~legal, -1e9), stop), 1)


def pack(panels, scorer, per_work):
    rows = len(panels)
    width = max(1, max(len(p.checks) for p in panels))
    x = torch.zeros(rows, width, 8)
    truth = torch.zeros(rows, width, dtype=torch.bool)
    for i, panel in enumerate(panels):
        for j, c in enumerate(panel.checks):
            x[i, j] = torch.tensor(c.inputs)
            truth[i, j] = c.useful
    rank = scorer(x.view(-1, 8))[:, 0].reshape(rows, width)
    if per_work:
        rank = (rank.sigmoid() / x[..., 4].clamp_min(.25)).clamp_min(1e-5).log()
    return x, rank.clamp(-8, 8), truth


def episode(policy, x, prior, truth, sample, guard=None):
    rows, width = prior.shape
    ids = torch.arange(rows)
    used = torch.zeros_like(truth)
    left = torch.full((rows,), BUDGET)
    live = torch.ones(rows, dtype=torch.bool)
    cost = (x[..., 4] * BUDGET).round().long()
    h = torch.zeros(rows, 16)
    logp, entropy = 0., 0.
    for _ in range(BUDGET):
        legal = (~used) & live[:, None] & (cost > 0) & (cost <= left[:, None])
        scores = policy(x, prior, legal, left, h)
        if guard is not None:
            # Diagnostic only. Restore adaptive's guard on the remaining legal
            # checks but retain learned ordering. It never sees usefulness.
            logits, margin = guard
            for i in range(rows):
                idx = torch.where(legal[i])[0]
                if len(idx) and should_defer(logits[i, idx].tolist(), margin, x[i, idx].tolist()):
                    scores[i, :-1] = -1e9
                elif len(idx):
                    scores[i, -1] = -1e9
        if sample:
            distribution = Categorical(logits=scores)
            act = distribution.sample()
            logp = logp + distribution.log_prob(act)
            entropy = entropy + distribution.entropy()
        else:
            act = scores.argmax(1)
        live = act != width
        a = act.clamp_max(width - 1)
        if not legal[ids[live], a[live]].all():
            raise ValueError("illegal review action")
        used[ids[live], a[live]] = True
        left = left - live * cost[ids, a]
        # Read only a chosen check's outcome after committing the action.
        hit = torch.zeros(rows)
        hit[live] = truth[ids[live], a[live]].float()
        h = policy.memory(torch.cat((x[ids, a], hit[:, None]), 1), h)
    hits = (truth & used).sum(1)
    work = BUDGET - left
    if sample:
        reward = hits - .06 * work - .12 * (used.sum(1) - hits)
        return -((reward - reward.mean()) * logp + .002 * entropy).mean()
    return [dict(work=w, hits=v, hits_per_budget=v/BUDGET, probes=p, available=k)
            for w, v, p, k in zip(work.tolist(), hits.tolist(), used.sum(1).tolist(), truth.sum(1).tolist())]


def fit(data, seed):
    torch.manual_seed(seed)
    policy = Allocator()
    opt = torch.optim.AdamW(policy.parameters(), lr=.004)
    for _ in range(240):
        idx = torch.randint(len(data[0]), (96,))
        loss = episode(policy, *(x[idx] for x in data), True)
        opt.zero_grad()
        loss.backward()
        nn.utils.clip_grad_norm_(policy.parameters(), 1., error_if_nonfinite=True)
        opt.step()
    return policy.eval()


@torch.no_grad()
def panel_report(panels, scorer, per_work, margin, policy):
    old = evaluate(panels, scorer(reference.inputs(panels)).tolist(), per_work=per_work, margin=margin)
    data = pack(panels, scorer, per_work)
    new = episode(policy, *data, False)
    x = data[0]
    logits = scorer(x.reshape(-1, 8)).reshape(*x.shape[:2], 7)
    guarded = episode(policy, *data, False, guard=(logits, margin))
    def totals(rows):
        return {k: sum(r[k] for r in rows) for k in ("hits", "work")}
    return dict(n=len(new), incumbent=totals(old), layered=totals(new), **paired(new, old),
                guarded={**totals(guarded), **paired(guarded, old)})


def fit_domain(generate):
    groups = {k: [] for k in ("train", "calibration", "holdout")}
    for split, panel in generate(2400):
        groups[split].append(panel)
    train, cal = groups["train"], groups["calibration"]
    scorer, margin, ranking, seed = incumbent(train, cal)
    density = ranking == "per_work"
    data = pack(train, scorer, density)
    models = {s: fit(data, s) for s in reference.SEEDS}
    def score(s):
        r = panel_report(cal, scorer, density, margin, models[s])["layered"]
        return r["hits"], -r["work"]
    selected = max(models, key=score)
    report = dict(seed=seed, margin=margin, ranking=ranking, layered_seed=selected,
                  partitions={k: reference.digest(reference.encode([asdict(p) for p in v]))
                              for k, v in groups.items()})
    return groups, scorer, models[selected], report


def run(generate):
    groups, scorer, model, report = fit_domain(generate)
    density, margin = report["ranking"] == "per_work", report["margin"]
    report["holdout"] = panel_report(groups["holdout"], scorer, density, margin, model)
    if generate == workstation:
        frozen = list(snapshots())
        data = [p for p, _ in frozen]
        report["snapshots"] = panel_report(data, scorer, density, margin, model)
        report["sources"] = {p.key: dict(metadata=m, **panel_report([p], scorer, density, margin, model))
                             for p, m in frozen}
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
