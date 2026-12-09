#!/usr/bin/env python3
"""Test BBK encoder transfer for selecting the first Fleetworks analysis lens."""

import argparse
import hashlib
import json
import math
from pathlib import Path
from typing import NamedTuple

import torch
from torch import nn
from torch.nn import functional as F

from features import Relation
from runner import FusedTemporal, MessageLayer, WIDTH, configure_torch, load_checkpoint


VARIANT = "cnn-gnn-gru-tcn"
LENSES = ("abstain", "change_investigation", "entity_link_review", "model_readiness")
FIELD_SLOTS = 8
OBSERVED_NODES = 1 + FIELD_SLOTS
CANDIDATE_NODES = OBSERVED_NODES + len(LENSES)
NODE_SIGNALS = 12
NODE_INPUTS = NODE_SIGNALS + 3 + len(LENSES)
SERIES_SIGNALS = 4
HISTORY_STEPS = 8
BATCH_SIZE = 8
EPOCHS = 32
LEARNING_RATE = 0.003

EVENT_DATE, REGION, ENTITY_CODE, ENTITY_SITE, AMOUNT, SEQUENCE, OUTCOME, SIGNAL = range(1, OBSERVED_NODES)
LENS_FIELDS = {
    "abstain": (),
    "change_investigation": (EVENT_DATE, REGION, AMOUNT),
    "entity_link_review": (ENTITY_CODE, ENTITY_SITE),
    "model_readiness": (SEQUENCE, OUTCOME, SIGNAL),
}
PRESENT, NUMERIC, DATE, DISTINCT, REPEATED, LARGEST_BLOCK, EXACT_COPY, DATE_SPAN = range(8)
ORDER, TARGET, GROUP_OR_LINK = range(8, 11)
DAY = 0
MEASURE_COVERAGE = 2
WEEK = 7 / 28  # The fixture encodes elapsed days divided by 28.
MAX_LINK_BLOCK = 24


class Inputs(NamedTuple):
    nodes: torch.Tensor
    adjacency: torch.Tensor
    history: torch.Tensor
    history_length: torch.Tensor


class LensPolicy(nn.Module):
    def __init__(self):
        super().__init__()
        self.node_input = nn.Linear(NODE_INPUTS, WIDTH)
        self.graph = nn.ModuleList([MessageLayer(), MessageLayer()])
        self.series_input = nn.Linear(SERIES_SIGNALS, WIDTH)
        self.temporal = FusedTemporal()
        self.temporal_input = nn.Linear(2 * WIDTH, WIDTH, bias=False)
        self.scorer = nn.Sequential(nn.Linear(3 * WIDTH, WIDTH), nn.SiLU(), nn.Linear(WIDTH, 1))

    def forward(self, inputs):
        nodes = F.silu(self.node_input(inputs.nodes))
        for layer in self.graph:
            nodes = layer(nodes, inputs.adjacency)

        root = nodes[:, 0]
        # These samples are ordered dataset aggregates. State never spans datasets.
        series = F.silu(self.series_input(inputs.history)) + root[:, None]
        temporal, _ = self.temporal(series, None)
        last = (inputs.history_length - 1).clamp_min(0)
        context = temporal[torch.arange(root.size(0)), last]
        context = self.temporal_input(context)
        root = root + context * (inputs.history_length > 0)[:, None]

        candidates = nodes[:, OBSERVED_NODES:]
        root = root[:, None].expand_as(candidates)
        return self.scorer(torch.cat((root, candidates, root * candidates), dim=-1)).squeeze(-1)


def load_cases(path):
    cases = {"train": [], "held_out": []}
    identities = set()
    with path.open(encoding="utf-8") as stream:
        for line in stream:
            row = json.loads(line)
            if row["version"] != 1 or row["split"] not in cases:
                raise ValueError("expected a v1 Fleetworks analysis fixture with a known split")
            if row["fixture_id"] in identities:
                raise ValueError("fixture appears more than once across the two splits")
            identities.add(row["fixture_id"])
            allowed = set(row["allowed_lenses"])
            if allowed != set(LENSES[1:]) or not all(
                set(row[key]) <= allowed for key in ("expected_lenses", "verified_lenses")
            ):
                raise ValueError("fixture lens labels do not match the benchmark's supported products")
            cases[row["split"]].append(row)
    if not all(cases.values()):
        raise ValueError("training and held-out fixtures are both required")
    return cases


def encode(observation):
    observed = torch.tensor(observation["nodes"], dtype=torch.float32)
    if observed.shape != (OBSERVED_NODES, NODE_SIGNALS):
        raise ValueError("v1 observations must contain the dataset node and its eight typed field slots")
    nodes = torch.zeros(CANDIDATE_NODES, NODE_INPUTS)
    nodes[:OBSERVED_NODES, :NODE_SIGNALS] = observed
    nodes[0, NODE_SIGNALS] = 1
    nodes[1:OBSERVED_NODES, NODE_SIGNALS + 1] = 1

    relations = torch.zeros(CANDIDATE_NODES, CANDIDATE_NODES, dtype=torch.uint8)
    for edge in observation["edges"]:
        source, target = edge["source"], edge["target"]
        if not all(0 <= node < OBSERVED_NODES for node in (source, target)) or source == target:
            raise ValueError("fixture graph references an invalid observed node")
        if edge["kind"] == "contains" and 0 in (source, target):
            relations[target, source] = Relation.ACTOR if source == 0 else Relation.OBSERVED
        elif edge["kind"] == "shared_presence" and source and target:
            relations[target, source] = Relation.NEARBY
        else:
            raise ValueError("fixture graph uses an unsupported relation")

    for slot, lens in enumerate(LENSES):
        candidate = OBSERVED_NODES + slot
        nodes[candidate, NODE_SIGNALS + 2] = 1
        nodes[candidate, NODE_SIGNALS + 3 + slot] = 1
        relations[candidate, 0] = Relation.ACTOR
        for field in LENS_FIELDS[lens]:
            relations[candidate, field] = Relation.TARGET

    edge_types = torch.arange(1, len(Relation))[:, None, None]
    adjacency = (relations == edge_types).float()
    adjacency /= adjacency.sum(dim=-1, keepdim=True).clamp_min(1)
    history, length = ordered_history(observation)
    if not (nodes.isfinite().all() and history.isfinite().all()):
        raise ValueError("fixture observations contain non-finite features")
    return Inputs(nodes, adjacency, history, torch.tensor(length))


def ordered_history(observation):
    history = torch.zeros(HISTORY_STEPS, SERIES_SIGNALS)
    if not observation.get("ordered", False):
        return history, 0
    values = torch.tensor(observation["series"], dtype=torch.float32)
    length = values.size(0)
    if not 1 <= length <= HISTORY_STEPS or values.shape != (length, SERIES_SIGNALS):
        raise ValueError("ordered summaries must contain up to eight four-signal time windows")
    if (values[1:, DAY] < values[:-1, DAY]).any():
        raise ValueError("analysis summary windows must be chronological")
    history[:length] = values
    return history, length


def stack_inputs(cases):
    # The adapter accepts only the final observed snapshot, never gold or receipts.
    frames = [encode(case["observations"][-1]) for case in cases]
    return Inputs(*(torch.stack(values) for values in zip(*frames)))


def rule(observation):
    # The v1 fixture provides these typed slots without any fixture or column names.
    nodes = observation["nodes"]
    date, group, amount = (nodes[index] for index in LENS_FIELDS["change_investigation"])
    code, site = (nodes[index] for index in LENS_FIELDS["entity_link_review"])
    sequence, target = nodes[SEQUENCE], nodes[OUTCOME]
    rows = observation["rows"]
    series = observation.get("series", []) if observation.get("ordered", False) else []
    if (
        series and date[DATE] > 0 and date[ORDER] and group[GROUP_OR_LINK]
        and amount[NUMERIC] > 0 and amount[TARGET] and WEEK <= date[DATE_SPAN] < 2 * WEEK
    ):
        cutoff = series[-1][DAY] - WEEK
        counts = [0, 0]
        for index, window in enumerate(series):
            block_size = (index + 1) * rows // len(series) - index * rows // len(series)
            counts[int(window[DAY] >= cutoff)] += round(window[MEASURE_COVERAGE] * block_size)
        if min(counts) >= 2:
            return "change_investigation"

    if all(
        field[GROUP_OR_LINK] and field[REPEATED] > 0
        and 2 <= round(field[LARGEST_BLOCK] * field[PRESENT] * rows) <= MAX_LINK_BLOCK
        for field in (code, site)
    ):
        return "entity_link_review"

    if (
        target[TARGET] and sequence[ORDER] and sequence[PRESENT] > 0
        and round(target[DISTINCT] * target[PRESENT] * rows) >= 2 and target[EXACT_COPY] < 1
    ):
        return "model_readiness"
    return "abstain"


def fit(inputs, labels, seed, donor=None):
    torch.manual_seed(seed)
    model = LensPolicy()
    if donor is not None:
        model.graph.load_state_dict(donor.graph.state_dict())
        model.temporal.load_state_dict(donor.temporal.state_dict())
    optimizer = torch.optim.AdamW(model.parameters(), lr=LEARNING_RATE)
    schedule = torch.Generator().manual_seed(seed)
    for _ in range(EPOCHS):
        for indices in torch.randperm(labels.size(0), generator=schedule).split(BATCH_SIZE):
            batch = Inputs(*(values.index_select(0, indices) for values in inputs))
            logits = model(batch)
            allowed = labels.index_select(0, indices)
            logp = F.log_softmax(logits, dim=-1)
            loss = -logp.masked_fill(~allowed, -torch.inf).logsumexp(dim=-1).mean()
            if not torch.isfinite(loss):
                raise ValueError("lens training produced a non-finite loss")
            optimizer.zero_grad(set_to_none=True)
            loss.backward()
            nn.utils.clip_grad_norm_(model.parameters(), 1.0, error_if_nonfinite=True)
            optimizer.step()
    return model.eval()


@torch.inference_mode()
def predict(model, inputs):
    return [LENSES[index] for index in model(inputs).argmax(dim=-1).tolist()]


def ratio(numerator, denominator):
    return numerator / denominator if denominator else None


def summarize(records, policy):
    chosen = [row[policy] for row in records]
    recommendations = sum(row["lens"] != "abstain" for row in chosen)
    useful_verified = sum(row["useful_verified"] for row in chosen)
    gold_recommendations = sum(bool(row["expected_lenses"]) for row in records)
    return {
        "cases": len(records),
        "recommendations": recommendations,
        "matching_first_choices": sum(row["matches_gold"] for row in chosen),
        "verified_recommendations": sum(row["verified"] for row in chosen),
        "useful_verified_choices": useful_verified,
        "recommendation_precision": ratio(useful_verified, recommendations),
        "useful_verified_recall": ratio(useful_verified, gold_recommendations),
        "abstentions": len(records) - recommendations,
        "correct_abstentions": sum(row["lens"] == "abstain" and row["matches_gold"] for row in chosen),
        "abstention_rate": ratio(len(records) - recommendations, len(records)),
    }


def assess(cases, predictions):
    records = []
    for index, case in enumerate(cases):
        expected = case["expected_lenses"]
        verified = case["verified_lenses"]
        record = {key: case[key] for key in ("fixture_id", "family", "expected_lenses", "verified_lenses")}
        for name, choices in predictions.items():
            lens = choices[index]
            matches = lens in (expected or ["abstain"])
            has_verification = lens in verified
            record[name] = {
                "lens": lens,
                "matches_gold": matches,
                "verified": has_verification,
                "useful_verified": matches and has_verification,
            }
        records.append(record)

    return {
        "cases": records,
        "overall": {name: summarize(records, name) for name in predictions},
        "by_task": {
            task: {
                name: summarize([row for row in records if row["family"] == task], name)
                for name in predictions
            }
            for task in sorted({row["family"] for row in records})
        },
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fixtures", required=True, type=Path)
    parser.add_argument("--checkpoint", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--seed", default=42, type=int)
    args = parser.parse_args()

    configure_torch()
    cases = load_cases(args.fixtures)
    train = cases["train"]
    train_inputs = stack_inputs(train)
    labels = torch.tensor([
        [lens in (case["expected_lenses"] or ["abstain"]) for lens in LENSES]
        for case in train
    ], dtype=torch.bool)
    donor = load_checkpoint(args.checkpoint, VARIANT)
    random = fit(train_inputs, labels, args.seed)
    transfer = fit(train_inputs, labels, args.seed, donor)

    held_out = cases["held_out"]
    test_inputs = stack_inputs(held_out)
    predictions = {
        "rule": [rule(case["observations"][-1]) for case in held_out],
        "random_init": predict(random, test_inputs),
        "bbk_init": predict(transfer, test_inputs),
    }
    report = {
        "version": 1,
        "task": "recommend the first supported lens or abstain",
        "fixtures_sha256": hashlib.sha256(args.fixtures.read_bytes()).hexdigest(),
        "bbk_checkpoint_sha256": hashlib.sha256(args.checkpoint.read_bytes()).hexdigest(),
        "seed": args.seed,
        "torch": str(torch.__version__),
        "epochs": EPOCHS,
        "learning_rate": LEARNING_RATE,
        "training_cases": len(train),
        "held_out_cases": len(held_out),
        "ordered_series_cases": {
            "train": int((train_inputs.history_length > 0).sum().item()),
            "held_out": int((test_inputs.history_length > 0).sum().item()),
        },
        "reused_bbk_modules": ["typed_message_passing", "gru", "causal_tcn"],
        "rule_priority": ["change_investigation", "entity_link_review", "model_readiness", "abstain"],
        "limitation": (
            "Tabular fields have no common spatial grid for the BBK CNN. Temporal state "
            "uses actual ordered dataset aggregates where available and resets per case. "
            "Fixtures contain no prior lens sessions."
        ),
        **assess(held_out, predictions),
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
