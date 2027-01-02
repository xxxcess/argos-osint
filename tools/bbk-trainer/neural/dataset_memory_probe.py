#!/usr/bin/env python3
"""Compare carried and reset GRU state on a single evidence-bearing follow-up."""

import argparse
import hashlib
import json
import math
from pathlib import Path
from typing import NamedTuple

import torch
from torch import nn
from torch.nn import functional as F

from dataset_benchmark import (
    LENSES,
    MULTISCALE_NODE_INPUTS,
    OBSERVED_NODES,
    PRODUCTS,
    SERIES_SUMMARY_INPUTS,
    VARIANT,
    encode,
    load_cases,
    multiscale_nodes,
    read_candidate_sets,
    summarize_series,
)
from runner import TCN_HISTORY, WIDTH, configure_torch, load_checkpoint


STAGES = ("analyzed", "verified", "published")
RECEIPT_FEATURES = len(LENSES) + len(STAGES)
LAGS = (1, TCN_HISTORY + 1)
HISTORY_STEPS = max(LAGS) + 1
BATCH_SIZE = 32
EPOCHS = 24
LEARNING_RATE = 0.008
SWA_EPOCHS = 6


class ProbeInputs(NamedTuple):
    nodes: torch.Tensor
    adjacency: torch.Tensor
    events: torch.Tensor
    history: torch.Tensor | None = None
    history_length: torch.Tensor | None = None


class Probes(NamedTuple):
    inputs: ProbeInputs
    eligible: torch.Tensor
    expected: torch.Tensor
    useful: torch.Tensor
    completed: torch.Tensor
    previous: torch.Tensor
    lags: torch.Tensor
    contrasts: list[tuple[int, int]]


def prepare(cases):
    inputs, masks, targets, useful, completed, previous, lags, contrasts = ([] for _ in range(8))
    for case in cases:
        # Receipts were run on this exact snapshot by the production verifier.
        snapshot = case["observations"][-1]
        frame = encode(snapshot)
        receipts = {receipt["lens"]: receipt for receipt in case["receipts"]}
        if len(receipts) != len(case["receipts"]) or set(receipts) != set(PRODUCTS):
            raise ValueError("a probe needs one committed receipt per analysis lens")
        if any(receipt["rows_read"] != snapshot["rows"] for receipt in receipts.values()):
            raise ValueError("receipt refers to a different row scope")
        eligible = torch.tensor([True, *(entry["eligible"] for entry in read_candidate_sets(
            snapshot["candidate_sets"],
        ))])
        statuses = {lens: [receipt[key] == "complete" for key in STAGES]
                    for lens, receipt in receipts.items()}
        gold = set(case["expected_lenses"])
        verified = set(case["verified_lenses"])
        if gold != verified or any(
            not all(statuses[lens]) or not any(
                finding["verification"] in {"observed", "inferred"}
                and (finding["denominator"] or 0) > 0
                and finding["evidence_rows"] > 0
                for finding in receipts[lens]["findings"]
            )
            for lens in verified
        ):
            raise ValueError("a credited lens requires authored expectations and verified source evidence")

        findings = torch.tensor([lens in verified for lens in LENSES])
        published = torch.tensor([False, *(all(statuses[lens]) for lens in PRODUCTS)])
        allowed_priors = eligible.nonzero().flatten().tolist()
        for lag in LAGS:
            no_analysis = len(inputs)
            for prior in allowed_priors:
                # The scripted first action is a plain inspection or an eligible
                # analysis. Only the executed action's coarse receipt is visible.
                events = torch.zeros(HISTORY_STEPS, RECEIPT_FEATURES)
                event = events[-(lag + 1)]
                event[prior] = 1
                if prior:
                    event[len(LENSES):] = torch.tensor(statuses[LENSES[prior]])
                expected = findings & eligible
                expected[prior] = False
                expected[0] = not expected.any()
                if prior and not (targets[no_analysis] & expected).any():
                    contrasts.append((no_analysis, len(inputs)))
                inputs.append(ProbeInputs(
                    frame.nodes, frame.adjacency, events, frame.history, frame.history_length,
                ))
                masks.append(eligible)
                targets.append(expected)
                useful.append(findings)
                completed.append(published)
                previous.append(prior)
                lags.append(lag)
    return Probes(
        ProbeInputs(*(torch.stack(values) for values in zip(*inputs))),
        torch.stack(masks), torch.stack(targets), torch.stack(useful), torch.stack(completed),
        torch.tensor(previous), torch.tensor(lags), contrasts,
    )


class FollowUpPolicy(nn.Module):
    def __init__(self, donor):
        super().__init__()
        self.graph = donor.graph.requires_grad_(False)
        self.temporal = donor.temporal.requires_grad_(False)
        self.node_input = nn.Linear(MULTISCALE_NODE_INPUTS, WIDTH)
        self.node_skip = nn.Linear(WIDTH, WIDTH, bias=False)
        self.skip_gate = nn.Parameter(torch.zeros(WIDTH))
        self.series_summary = nn.Sequential(
            nn.Linear(SERIES_SUMMARY_INPUTS, WIDTH),
            nn.SiLU(),
            nn.Linear(WIDTH, WIDTH),
        )
        # Learnable biased subspace projection lets the adapter steer the frozen BBK GRU
        # into a high-retention regime on idle steps without leaking past reset_gru=True.
        self.receipt_input = nn.Sequential(
            nn.Linear(RECEIPT_FEATURES, WIDTH),
            nn.SiLU(),
            nn.Linear(WIDTH, WIDTH),
        )
        self.context = nn.Linear(2 * WIDTH, WIDTH)
        self.root_norm = nn.LayerNorm(WIDTH)
        self.memory_norm = nn.LayerNorm(WIDTH)
        self.candidate_norm = nn.LayerNorm(WIDTH)
        self.scorer = nn.Sequential(nn.Linear(3 * WIDTH, WIDTH), nn.SiLU(), nn.Linear(WIDTH, 1))

    def forward(self, inputs, *, reset_gru=False):
        raw_nodes = F.silu(self.node_input(multiscale_nodes(inputs.nodes)))
        nodes = raw_nodes
        for layer in self.graph:
            nodes = layer(nodes, inputs.adjacency)
        nodes = nodes + torch.tanh(self.skip_gate) * self.node_skip(raw_nodes)
        root = nodes[:, 0]
        if inputs.history is not None and inputs.history_length is not None:
            summary_features, has_history = summarize_series(inputs.history, inputs.history_length)
            root = root + self.series_summary(summary_features) * has_history
        history = self.receipt_input(inputs.events)
        temporal, _ = self.temporal(history, None, reset_gru=reset_gru)
        root = self.root_norm(root) + self.memory_norm(self.context(temporal[:, -1]))
        candidates = self.candidate_norm(nodes[:, OBSERVED_NODES:])
        root = root[:, None].expand_as(candidates)
        return self.scorer(torch.cat((root, candidates, root * candidates), dim=-1)).squeeze(-1)


def fit(probes, checkpoint, seed):
    torch.manual_seed(seed)
    model = FollowUpPolicy(load_checkpoint(checkpoint, VARIANT))
    trainable = [parameter for parameter in model.parameters() if parameter.requires_grad]
    optimizer = torch.optim.AdamW(trainable, lr=LEARNING_RATE, weight_decay=0.01)
    total_steps = max(1, EPOCHS * math.ceil(probes.expected.size(0) / BATCH_SIZE))
    scheduler = torch.optim.lr_scheduler.CosineAnnealingLR(
        optimizer, T_max=total_steps, eta_min=LEARNING_RATE * 0.05,
    )
    schedule = torch.Generator().manual_seed(seed)
    swa_state = None
    swa_count = 0
    for epoch in range(EPOCHS):
        for indices in torch.randperm(probes.expected.size(0), generator=schedule).split(BATCH_SIZE):
            batch = ProbeInputs(*(
                value.index_select(0, indices) if value is not None else None
                for value in probes.inputs
            ))
            logp = F.log_softmax(model(batch), dim=-1)
            expected = probes.expected.index_select(0, indices)
            loss = -logp.masked_fill(~expected, -torch.inf).logsumexp(dim=-1).mean()
            if not torch.isfinite(loss):
                raise ValueError("receipt probe produced a non-finite loss")
            optimizer.zero_grad(set_to_none=True)
            loss.backward()
            nn.utils.clip_grad_norm_(trainable, 1.0, error_if_nonfinite=True)
            optimizer.step()
            scheduler.step()
        if epoch >= EPOCHS - SWA_EPOCHS:
            if swa_state is None:
                swa_state = {key: value.detach().clone() for key, value in model.state_dict().items()}
            else:
                for key, value in model.state_dict().items():
                    if value.is_floating_point():
                        swa_state[key] += value.detach()
            swa_count += 1
    if swa_count > 0:
        for key, value in swa_state.items():
            if value.is_floating_point():
                swa_state[key] /= swa_count
        model.load_state_dict(swa_state)
    return model.eval()


def score(probes, logits):
    raw = logits.argmax(dim=1)
    action = logits.masked_fill(~probes.eligible, -torch.inf).argmax(dim=1)
    row = torch.arange(len(action))
    correct = probes.expected[row, action]
    useful = probes.useful[row, action]
    duplicates = useful & (action == probes.previous)
    fresh = useful & ~duplicates
    blocked = ~probes.eligible[row, raw]
    unsupported = (action != 0) & ~probes.completed[row, action]
    empty = (action != 0) & probes.completed[row, action] & ~useful
    result = {}
    for lag in LAGS:
        keep = probes.lags == lag
        pairs = [(left, right) for left, right in probes.contrasts if keep[left]]
        if not pairs:
            raise ValueError("each lag needs identical observations with different follow-up targets")
        left, right = zip(*pairs)
        cases = keep.sum().item()
        findings = fresh[keep].sum().item()
        result[str(lag)] = {
            "followup_decisions": cases,
            "correct": correct[keep].sum().item(),
            "available_new_findings": probes.expected[keep, 1:].any(dim=1).sum().item(),
            "new_verified_findings": findings,
            "verified_findings_per_followup": findings / cases,
            "duplicates": duplicates[keep].sum().item(),
            "blocked_proposals": blocked[keep].sum().item(),
            "unsupported_executions": unsupported[keep].sum().item(),
            "completed_without_useful_findings": empty[keep].sum().item(),
            "contrasts": len(pairs),
            "contrasts_both_correct": (correct[list(left)] & correct[list(right)]).sum().item(),
            "contrast_choices_changed": (action[list(left)] != action[list(right)]).sum().item(),
            "contrast_max_logit_delta": (logits[list(left)] - logits[list(right)]).abs().max().item(),
        }
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fixtures", required=True, type=Path)
    parser.add_argument("--checkpoint", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--seed", default=42, type=int)
    args = parser.parse_args()
    if not 0 <= args.seed < 1 << 64:
        parser.error("seed must be a 64-bit unsigned integer")

    configure_torch()
    cases = load_cases(args.fixtures)
    train, held_out = (prepare(cases[split]) for split in ("train", "held_out"))
    model = fit(train, args.checkpoint, args.seed)
    with torch.inference_mode():
        policies = {
            name: score(held_out, model(held_out.inputs, reset_gru=reset))
            for name, reset in (("carry_gru", False), ("reset_gru", True))
        }
    if policies["reset_gru"][str(max(LAGS))]["contrast_max_logit_delta"] > 1e-6:
        raise ValueError("an out-of-window receipt changed a reset-GRU decision")

    report = {
        "fixtures_sha256": hashlib.sha256(args.fixtures.read_bytes()).hexdigest(),
        "checkpoint_sha256": hashlib.sha256(args.checkpoint.read_bytes()).hexdigest(),
        "seed": args.seed,
        "epochs": EPOCHS,
        "train_fixtures": len(cases["train"]),
        "held_out_fixtures": len(cases["held_out"]),
        "training_decisions": train.expected.size(0),
        "policies_by_receipt_lag": policies,
        "limitations": [
            "Scripted initial action and one scored follow-up on the same row scope.",
            "Lag inserts idle observations without revealing fresh rows or evidence.",
            "Both variants use the same graph, GRU, TCN and readout weights fitted with GRU carry.",
            "A useful, source-verified receipt earns at most one finding on this corpus.",
        ],
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
