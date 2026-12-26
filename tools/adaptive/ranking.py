"""Train a candidate-level head separately from STOP, WAIT and recipe outputs."""
import torch
from torch import nn
from evaluate import calibrate_margin, evaluate, summarize


class Ranked(nn.Module):
    def __init__(self, base, rank):
        super().__init__()
        self.base = base
        self.rank = rank

    def forward(self, x):
        return torch.cat((self.rank(x), self.base(x)[:, 1:]), dim=1)


def fit_rank(x, y, xc, yc):
    # Convex logistic fit with a fixed ridge penalty. No holdout input.
    def fit(features, target, positive=False):
        layer = nn.Linear(features.shape[1], 1)
        with torch.no_grad():
            layer.weight.fill_(float(positive))
            layer.bias.zero_()
        optimizer = torch.optim.LBFGS(layer.parameters(), max_iter=80, line_search_fn="strong_wolfe")

        def closure():
            optimizer.zero_grad()
            loss = nn.functional.binary_cross_entropy_with_logits(layer(features), target[:, :1])
            loss = loss + .0001 * layer.weight.square().sum()
            loss.backward()
            return loss

        optimizer.step(closure)
        return layer.eval().requires_grad_(False)

    rank = fit(x, y)
    before = rank(xc)
    scaling = fit(before, yc, positive=True)
    # Only allow order-preserving rescaling that improves calibration-set Brier.
    def brier(z):
        return float((z.sigmoid() - yc[:, :1]).square().mean())

    raw = brier(before)
    if scaling.weight.item() > 0 and brier(scaling(before)) < raw:
        rank.weight.mul_(scaling.weight)
        rank.bias.mul_(scaling.weight.item()).add_(scaling.bias)
    return rank, {"raw_brier": raw, "selected_brier": brier(rank(xc))}


def select_rank(base, rank, calibration, xc):
    variants = {"shared": base, "independent": Ranked(base, rank),
                "per_work": Ranked(base, rank)}
    summaries = {}
    for name, model in variants.items():
        scores = model(xc).tolist()
        per_work = name == "per_work"
        margin = calibrate_margin(calibration, scores, per_work=per_work)
        summaries[name] = dict(margin=margin, **summarize(evaluate(calibration, scores, margin=margin, per_work=per_work)))
    # Prefer the existing scorer on exact ties.
    eligible = [k for k, row in summaries.items() if row["work"] <= summaries["shared"]["work"]]
    winner = max(eligible, key=lambda k: (summaries[k]["hits_per_budget"], -summaries[k]["work"]))
    return variants[winner], summaries[winner]["margin"], dict(selected=winner, calibration=summaries)
