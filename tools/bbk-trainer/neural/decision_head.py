"""Parameter-matched action scorers for the shared policy representations."""

import torch
from torch import nn


HEADS = ("dense", "moe", "hybrid")
DECISION_FEATURES = 96
ROUTER_FEATURES = 64
EXPERT_COUNT = 3
EXPERTS_PER_DECISION = 2


def scorer(width):
    return nn.Sequential(
        nn.Linear(DECISION_FEATURES, width),
        nn.SiLU(),
        nn.Linear(width, width),
        nn.SiLU(),
        nn.Linear(width, 1),
    )


class DecisionHead(nn.Module):
    """Score a candidate set with a shared scorer, routed experts, or both."""

    def __init__(self, kind):
        super().__init__()
        if kind not in HEADS:
            raise ValueError(f"unknown decision head {kind!r}")

        # These widths keep total trainable head parameters within 1.3%.
        shared_width = {"dense": 41, "hybrid": 33}.get(kind)
        self.shared = scorer(shared_width) if shared_width is not None else None
        if kind == "dense":
            self.router = None
            self.experts = nn.ModuleList()
        else:
            width = 16 if kind == "moe" else 4
            self.router = nn.Linear(ROUTER_FEATURES, EXPERT_COUNT)
            self.experts = nn.ModuleList(scorer(width) for _ in range(EXPERT_COUNT))

    def routing(self, context):
        """Return the expert indices and normalized weights for each decision."""
        if self.router is None:
            return None
        logits, indices = self.router(context).topk(EXPERTS_PER_DECISION, dim=-1)
        return indices, logits.softmax(dim=-1)

    def forward(self, decision_features, context):
        shared_scores = (
            self.shared(decision_features).squeeze(-1)
            if self.shared is not None
            else decision_features.new_zeros(decision_features.shape[:-1])
        )
        routes = self.routing(context)
        if routes is None:
            return shared_scores

        indices, weights = routes
        scores = shared_scores
        for expert_index, expert in enumerate(self.experts):
            rows, slots = (indices == expert_index).nonzero(as_tuple=True)
            if rows.numel() == 0:
                continue
            selected = decision_features.index_select(0, rows)
            weighted_scores = expert(selected).squeeze(-1) * weights[rows, slots, None]
            scores = scores.index_add(0, rows, weighted_scores)
        return scores
