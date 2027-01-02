#!/usr/bin/env python3
"""Benchmark graph and Deep Sets policies for the first Fleetworks analysis lens."""

import argparse
import hashlib
import json
import math
import random
import re
from itertools import combinations
from pathlib import Path
from typing import NamedTuple

import torch
from torch import nn
from torch.nn import functional as F

from features import Relation
from runner import FusedTemporal, MessageLayer, WIDTH, configure_torch, load_checkpoint


VARIANT = "cnn-gnn-gru-tcn"
LENSES = ("abstain", "change_investigation", "entity_link_review", "model_readiness")
PRODUCTS = LENSES[1:]
FEATURE_SCHEMA = "dataset-profile-pairs-v1"
SET_COLUMN_SIGNALS = 12
SET_PAIR_SIGNALS = 4
SET_WIDTH = 16
MAX_SET_COLUMNS = 64
MAX_SET_PAIRS = MAX_SET_COLUMNS * (MAX_SET_COLUMNS - 1) // 2
PARITY_TOLERANCE = 0.00002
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


class SetInputs(NamedTuple):
    columns: torch.Tensor
    column_mask: torch.Tensor
    pairs: torch.Tensor
    pair_mask: torch.Tensor
    eligible: torch.Tensor


def masked_mean(values, mask):
    weights = mask.unsqueeze(-1)
    return (values * weights).sum(dim=-2) / weights.sum(dim=-2).clamp_min(1)


class SetLensPolicy(nn.Module):
    """Shared field and pair encoders, reductions, and a per-lens scorer."""

    def __init__(self):
        super().__init__()
        self.columns = nn.Linear(SET_COLUMN_SIGNALS, SET_WIDTH)
        self.pairs = nn.Linear(SET_PAIR_SIGNALS, SET_WIDTH)
        self.hidden = nn.Linear(2 * SET_WIDTH + len(PRODUCTS), SET_WIDTH)
        self.scorer = nn.Linear(SET_WIDTH, 1)
        self.abstain_logit = nn.Parameter(torch.zeros(()))
        self.register_buffer("lens_type", torch.eye(len(PRODUCTS)), persistent=False)

    def forward(self, inputs):
        columns = masked_mean(F.relu(self.columns(inputs.columns)), inputs.column_mask)
        pairs = masked_mean(F.relu(self.pairs(inputs.pairs)), inputs.pair_mask)
        lens = self.lens_type.unsqueeze(0).expand(columns.size(0), -1, -1)
        hidden = F.relu(self.hidden(torch.cat((columns, pairs, lens), dim=-1)))
        scores = self.scorer(hidden).squeeze(-1)
        return torch.cat((self.abstain_logit.expand(columns.size(0), 1), scores), dim=1)


NODE_SCALE_K = 20.0
NODE_SCALE_NORM = math.log1p(NODE_SCALE_K)
MULTISCALE_NODE_INPUTS = NODE_SIGNALS * 3 + (NODE_INPUTS - NODE_SIGNALS)
SERIES_SUMMARY_INPUTS = SERIES_SIGNALS * 3


def multiscale_nodes(nodes):
    """Expand bounded continuous profile signals with near-0 and near-1 log scales."""
    signals = nodes[..., :NODE_SIGNALS]
    flags = nodes[..., NODE_SIGNALS:]
    clamped = signals.clamp(0.0, 1.0)
    near_zero = torch.log1p(NODE_SCALE_K * clamped) / NODE_SCALE_NORM
    near_one = torch.log1p(NODE_SCALE_K * (1.0 - clamped)) / NODE_SCALE_NORM
    return torch.cat((signals, near_zero, near_one, flags), dim=-1)


def summarize_series(history, history_length):
    """Summarize ordered time windows as masked (first, last, mean) with zero-length gating."""
    batch_size, steps = history.size(0), history.size(1)
    rows = torch.arange(batch_size, device=history.device)
    last = (history_length - 1).clamp_min(0)
    first_window = history[:, 0]
    last_window = history[rows, last]
    step_index = torch.arange(steps, device=history.device)[None, :]
    valid = (step_index < history_length[:, None]).float().unsqueeze(-1)
    mean_window = (history * valid).sum(dim=1) / valid.sum(dim=1).clamp_min(1.0)
    has_history = (history_length > 0).float()[:, None]
    return torch.cat((first_window, last_window, mean_window), dim=-1), has_history


class LensPolicy(nn.Module):
    def __init__(self):
        super().__init__()
        self.node_input = nn.Linear(MULTISCALE_NODE_INPUTS, WIDTH)
        self.node_skip = nn.Linear(WIDTH, WIDTH, bias=False)
        self.skip_gate = nn.Parameter(torch.zeros(WIDTH))
        self.graph = nn.ModuleList([MessageLayer(), MessageLayer()])
        self.series_input = nn.Linear(SERIES_SIGNALS, WIDTH)
        self.series_summary = nn.Sequential(
            nn.Linear(SERIES_SUMMARY_INPUTS, WIDTH),
            nn.SiLU(),
            nn.Linear(WIDTH, WIDTH),
        )
        self.temporal = FusedTemporal()
        self.temporal_input = nn.Linear(2 * WIDTH, WIDTH, bias=False)
        self.root_norm = nn.LayerNorm(WIDTH)
        self.context_norm = nn.LayerNorm(WIDTH)
        self.candidate_norm = nn.LayerNorm(WIDTH)
        self.scorer = nn.Sequential(nn.Linear(3 * WIDTH, WIDTH), nn.SiLU(), nn.Linear(WIDTH, 1))

    def forward(self, inputs):
        raw_nodes = F.silu(self.node_input(multiscale_nodes(inputs.nodes)))
        nodes = raw_nodes
        for layer in self.graph:
            nodes = layer(nodes, inputs.adjacency)
        nodes = nodes + torch.tanh(self.skip_gate) * self.node_skip(raw_nodes)

        root = nodes[:, 0]
        # These samples are ordered dataset aggregates. State never spans datasets.
        series = F.silu(self.series_input(inputs.history)) + root[:, None]
        temporal, _ = self.temporal(series, None)
        last = (inputs.history_length - 1).clamp_min(0)
        temporal_out = self.temporal_input(temporal[torch.arange(root.size(0), device=root.device), last])
        summary_features, has_history = summarize_series(inputs.history, inputs.history_length)
        context = self.context_norm(temporal_out + self.series_summary(summary_features))
        root = self.root_norm(root) + context * has_history

        candidates = self.candidate_norm(nodes[:, OBSERVED_NODES:])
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


def read_candidate_sets(sets):
    by_lens = {entry["lens"]: entry for entry in sets}
    if len(sets) != len(PRODUCTS) or set(by_lens) != set(PRODUCTS):
        raise ValueError("Deep Sets expects one observation for each supported lens")
    if any(type(entry["eligible"]) is not bool for entry in by_lens.values()):
        raise ValueError("lens eligibility must be a preflight Boolean")
    if any(not 1 <= len(entry["columns"]) <= MAX_SET_COLUMNS or len(entry["pairs"]) > MAX_SET_PAIRS
           for entry in by_lens.values()):
        raise ValueError("lens features exceed the portable runtime's set dimensions")
    return [by_lens[lens] for lens in PRODUCTS]


def pad_sets(examples, field, width):
    count = max(1, max(len(entry[field]) for sets in examples for entry in sets))
    data = torch.zeros(len(examples), len(PRODUCTS), count, width)
    mask = torch.zeros(len(examples), len(PRODUCTS), count, dtype=torch.bool)
    for row, sets in enumerate(examples):
        for slot, entry in enumerate(sets):
            values = entry[field]
            if not values:
                continue
            matrix = torch.tensor(values, dtype=torch.float32)
            if matrix.shape != (len(values), width) or not ((matrix >= 0) & (matrix <= 1)).all():
                raise ValueError(f"invalid Deep Sets {field} feature vectors")
            data[row, slot, :len(values)] = matrix
            mask[row, slot, :len(values)] = True
    return data, mask


def stack_set_inputs(examples, *, without_pairs=False):
    examples = [read_candidate_sets(entries) for entries in examples]
    columns, column_mask = pad_sets(examples, "columns", SET_COLUMN_SIGNALS)
    if without_pairs:
        examples = [[{**entry, "pairs": []} for entry in entries] for entries in examples]
    pairs, pair_mask = pad_sets(examples, "pairs", SET_PAIR_SIGNALS)
    eligible = torch.tensor([[True, *(entry["eligible"] for entry in entries)] for entries in examples])
    return SetInputs(columns, column_mask, pairs, pair_mask, eligible)


def final_candidate_sets(cases):
    return [case["observations"][-1]["candidate_sets"] for case in cases]


def rule(observation, available=PRODUCTS):
    # The v1 fixture provides these typed slots without any fixture or column names.
    nodes = observation["nodes"]
    date, group, amount = (nodes[index] for index in LENS_FIELDS["change_investigation"])
    code, site = (nodes[index] for index in LENS_FIELDS["entity_link_review"])
    sequence, target = nodes[SEQUENCE], nodes[OUTCOME]
    rows = observation["rows"]
    series = observation.get("series", []) if observation.get("ordered", False) else []
    if (
        "change_investigation" in available and series and date[DATE] > 0
        and date[ORDER] and group[GROUP_OR_LINK]
        and amount[NUMERIC] > 0 and amount[TARGET] and WEEK <= date[DATE_SPAN] < 2 * WEEK
    ):
        cutoff = series[-1][DAY] - WEEK
        counts = [0, 0]
        for index, window in enumerate(series):
            block_size = (index + 1) * rows // len(series) - index * rows // len(series)
            counts[int(window[DAY] >= cutoff)] += round(window[MEASURE_COVERAGE] * block_size)
        if min(counts) >= 2:
            return "change_investigation"

    if "entity_link_review" in available and all(
        field[GROUP_OR_LINK] and field[REPEATED] > 0
        and 2 <= round(field[LARGEST_BLOCK] * field[PRESENT] * rows) <= MAX_LINK_BLOCK
        for field in (code, site)
    ):
        return "entity_link_review"

    if (
        "model_readiness" in available and target[TARGET] and sequence[ORDER] and sequence[PRESENT] > 0
        and round(target[DISTINCT] * target[PRESENT] * rows) >= 2 and target[EXACT_COPY] < 1
    ):
        return "model_readiness"
    return "abstain"


GRAPH_LEARNING_RATE = 0.005
GRAPH_SWA_EPOCHS = 6


def fit(inputs, labels, seed, donor=None, *, architecture=LensPolicy, frozen_backbone=False):
    torch.manual_seed(seed)
    model = architecture()
    if donor is not None:
        model.graph.load_state_dict(donor.graph.state_dict())
        model.temporal.load_state_dict(donor.temporal.state_dict())
    if frozen_backbone:
        model.graph.requires_grad_(False)
        model.temporal.requires_grad_(False)
    trainable = [parameter for parameter in model.parameters() if parameter.requires_grad]
    is_graph = architecture is LensPolicy
    lr = GRAPH_LEARNING_RATE if is_graph else LEARNING_RATE
    optimizer = torch.optim.AdamW(trainable, lr=lr, weight_decay=0.01)
    total_steps = max(1, EPOCHS * math.ceil(labels.size(0) / BATCH_SIZE))
    scheduler = (
        torch.optim.lr_scheduler.CosineAnnealingLR(optimizer, T_max=total_steps, eta_min=lr * 0.05)
        if is_graph else None
    )
    schedule = torch.Generator().manual_seed(seed)
    swa_state = None
    swa_count = 0
    for epoch in range(EPOCHS):
        for indices in torch.randperm(labels.size(0), generator=schedule).split(BATCH_SIZE):
            batch = type(inputs)(*(values.index_select(0, indices) for values in inputs))
            logits = model(batch)
            allowed = labels.index_select(0, indices)
            logp = F.log_softmax(logits, dim=-1)
            loss = -logp.masked_fill(~allowed, -torch.inf).logsumexp(dim=-1).mean()
            if not torch.isfinite(loss):
                raise ValueError("lens training produced a non-finite loss")
            optimizer.zero_grad(set_to_none=True)
            loss.backward()
            nn.utils.clip_grad_norm_(trainable, 1.0, error_if_nonfinite=True)
            optimizer.step()
            if scheduler is not None:
                scheduler.step()
        if is_graph and epoch >= EPOCHS - GRAPH_SWA_EPOCHS:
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


def choices_for(logits, eligible=None):
    if eligible is not None:
        logits = logits.masked_fill(~eligible, -torch.inf)
    return [LENSES[index] for index in logits.argmax(dim=-1).tolist()]


def shuffled_sets(entries, rng):
    copies = [dict(entry, columns=list(entry["columns"]), pairs=list(entry["pairs"])) for entry in entries]
    rng.shuffle(copies)
    for entry in copies:
        rng.shuffle(entry["columns"])
        rng.shuffle(entry["pairs"])
    return copies


@torch.inference_mode()
def check_set_order(model, examples, baseline, eligible, seed):
    rng = random.Random(seed)
    original_choices = choices_for(baseline, eligible)
    trials, changed, max_error = 4, 0, 0.0
    for _ in range(trials):
        shuffled = stack_set_inputs([shuffled_sets(entries, rng) for entries in examples])
        shifted = model(shuffled)
        changed += sum(left != right for left, right in zip(original_choices, choices_for(shifted, shuffled.eligible)))
        max_error = max(max_error, float((baseline - shifted).abs().max()))
    return {
        "trials_per_case": trials,
        "cases_per_trial": len(examples),
        "choices_changed": changed,
        "max_abs_logit_difference": max_error,
        "passed": changed == 0 and max_error <= PARITY_TOLERANCE,
    }


def affine(layer, values):
    return [
        bias + math.fsum(weight * value for weight, value in zip(weights, values))
        for weights, bias in zip(layer["weights"], layer["bias"])
    ]


def reference_pool(layer, values):
    encoded = [[max(0.0, value) for value in affine(layer, item)] for item in values]
    if not encoded:
        return [0.0] * SET_WIDTH
    return [math.fsum(channel) / len(encoded) for channel in zip(*encoded)]


def reference_logits(artifact, entries):
    """Score the versioned, row-major weights using only scalar arithmetic."""
    logits = [artifact["abstain_logit"]]
    for index, entry in enumerate(read_candidate_sets(entries)):
        columns = reference_pool(artifact["columns"], entry["columns"])
        pairs = reference_pool(artifact["pairs"], entry["pairs"])
        lens = [float(index == slot) for slot in range(len(PRODUCTS))]
        hidden = [max(0.0, value) for value in affine(artifact["hidden"], columns + pairs + lens)]
        logits.append(affine(artifact["scorer"], hidden)[0])
    return logits


def reference_choice(logits, entries):
    eligible = [True, *(entry["eligible"] for entry in read_candidate_sets(entries))]
    selected = max((slot for slot, allowed in enumerate(eligible) if allowed), key=logits.__getitem__)
    return LENSES[selected]


def layer_weights(layer):
    return {"weights": layer.weight.detach().tolist(), "bias": layer.bias.detach().tolist()}


@torch.inference_mode()
def export_head(model, train, test, test_logits, evaluated, permutation, provenance, path):
    scores = evaluated["overall"]["deep_sets"]
    qualification = {
        "held_out_cases": scores["cases"],
        "supported_cases": sum(bool(case["verified_lenses"]) for case in evaluated["cases"]),
        "correct": scores["matching_first_choices"],
        "useful_verified_choices": scores["useful_verified_choices"],
        "unsupported_launches": scores["recommendations"] - scores["verified_recommendations"],
    }
    artifact = {
        "version": 1,
        "feature_schema": FEATURE_SCHEMA,
        "lenses": list(PRODUCTS),
        "abstain_logit": model.abstain_logit.item(),
        "qualification": qualification,
        "provenance": provenance,
        **{name: layer_weights(getattr(model, name)) for name in ("columns", "pairs", "hidden", "scorer")},
    }
    with_pairs = next((entries for entries in train if any(entry["pairs"] for entry in entries)), train[0])
    other_samples = [entries for entries in train[:4] if entries is not with_pairs]
    sample = [read_candidate_sets(entries) for entries in [with_pairs, *other_samples[:3]]]
    sample_inputs = stack_set_inputs(sample)
    sample_logits = model(sample_inputs)
    artifact["parity_cases"] = [
        {"candidate_sets": entries, "expected_logits": logits, "expected_choice": choice}
        for entries, logits, choice in zip(sample, sample_logits.tolist(), choices_for(sample_logits, sample_inputs.eligible))
    ]

    max_error, changed = 0.0, 0
    for entries, expected in zip([*test, *sample], [*test_logits.tolist(), *sample_logits.tolist()]):
        reference = reference_logits(artifact, entries)
        max_error = max(max_error, *(abs(left - right) for left, right in zip(reference, expected)))
        changed += reference_choice(reference, entries) != reference_choice(expected, entries)

    qualified = (
        qualification["held_out_cases"] > 0
        and qualification["useful_verified_choices"] > 0
        and qualification["unsupported_launches"] == 0
        and any(entry["pairs"] for settings in sample for entry in settings)
        and permutation["passed"] and changed == 0 and max_error <= PARITY_TOLERANCE
    )
    digest = None
    if qualified and path is not None:
        payload = (json.dumps(artifact, indent=2, allow_nan=False) + "\n").encode()
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(payload)
        digest = hashlib.sha256(payload).hexdigest()
    return {
        "qualified": qualified,
        "written": digest is not None,
        "sha256": digest,
        "qualification": qualification,
        "runtime_parity": {"cases": len(test) + len(sample), "choices_changed": changed,
                           "max_abs_logit_difference": max_error, "tolerance": PARITY_TOLERANCE},
    }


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
        "unsupported_recommendations": sum(row["unsupported_recommendation"] for row in chosen),
        "useful_verified_choices": useful_verified,
        "recommendation_precision": ratio(useful_verified, recommendations),
        "useful_verified_recall": ratio(useful_verified, gold_recommendations),
        "abstentions": len(records) - recommendations,
        "correct_abstentions": sum(row["lens"] == "abstain" and row["matches_gold"] for row in chosen),
        "abstention_rate": ratio(len(records) - recommendations, len(records)),
    }


def summarize_lens(records, policy, lens):
    chosen = [row[policy] for row in records if row[policy]["lens"] == lens]
    useful = sum(row["useful_verified"] for row in chosen)
    return {
        "gold_cases": sum(lens in row["expected_lenses"] for row in records),
        "verified_cases": sum(lens in row["verified_lenses"] for row in records),
        "recommendations": len(chosen),
        "verified_recommendations": sum(row["verified"] for row in chosen),
        "useful_verified_choices": useful,
        "recommendation_precision": ratio(useful, len(chosen)),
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
                "unsupported_recommendation": lens != "abstain" and not has_verification,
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
        "by_lens": {
            lens: {name: summarize_lens(records, name, lens) for name in predictions}
            for lens in PRODUCTS
        },
    }


def paired_counts(records, left, right):
    counts = {}
    for key in ("matches_gold", "useful_verified", "unsupported_recommendation"):
        both, left_only, right_only, neither = 0, 0, 0, 0
        for row in records:
            first, second = row[left][key], row[right][key]
            both += first and second
            left_only += first and not second
            right_only += second and not first
            neither += not first and not second
        counts[key] = {
            "both": both,
            "left_only": left_only,
            "right_only": right_only,
            "neither": neither,
            "left_minus_right": left_only - right_only,
        }
    return counts


def paired_comparisons(records, policies):
    by_task = {
        task: [row for row in records if row["family"] == task]
        for task in sorted({row["family"] for row in records})
    }
    return [
        {
            "left": left,
            "right": right,
            "overall": paired_counts(records, left, right),
            "by_task": {task: paired_counts(rows, left, right) for task, rows in by_task.items()},
        }
        for left, right in combinations(policies, 2)
    ]


def named_donors(specifications):
    reserved = {"bbk_init", "random_init", "random_frozen", "rule", "deep_sets", "deep_sets_no_pairs"}
    donors = {}
    for specification in specifications:
        name, separator, path = specification.partition("=")
        if not separator or not path or not re.fullmatch(r"[a-z][a-z0-9_-]*", name):
            raise ValueError("each --donor must be a lower-case NAME=PATH")
        if name in reserved or name in donors:
            raise ValueError(f"duplicate or reserved donor name {name}")
        donors[name] = Path(path)
    return donors


def pair_evidence(examples):
    return {
        "cases_with_pairs": sum(any(entry["pairs"] for entry in entries) for entries in examples),
        "cases_with_repeated_joint_blocks": sum(
            any(pair[2] > 0 for entry in entries for pair in entry["pairs"]) for entries in examples
        ),
        "vectors_by_lens": {
            lens: sum(len(entry["pairs"]) for entries in examples for entry in entries if entry["lens"] == lens)
            for lens in PRODUCTS
        },
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fixtures", required=True, type=Path)
    donor_arguments = parser.add_mutually_exclusive_group(required=True)
    donor_arguments.add_argument("--checkpoint", type=Path, help="existing fine-tuned transfer comparison")
    donor_arguments.add_argument("--donor", action="append", metavar="NAME=PATH",
                                 help="compare named checkpoints with frozen graph and temporal weights")
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--head-output", type=Path, help="write qualified Deep Sets weights with runtime parity cases")
    parser.add_argument("--seed", default=42, type=int)
    args = parser.parse_args()
    if not 0 <= args.seed < 1 << 64:
        parser.error("benchmark seed must be a 64-bit unsigned integer")
    if args.head_output is not None and args.head_output.resolve() == args.output.resolve():
        parser.error("benchmark report and head output must be different files")
    try:
        donors = named_donors(args.donor or [])
    except ValueError as error:
        parser.error(str(error))

    configure_torch()
    cases = load_cases(args.fixtures)
    train = cases["train"]
    train_inputs = stack_inputs(train)
    train_sets = final_candidate_sets(train)
    labels = torch.tensor([
        [lens in (case["expected_lenses"] or ["abstain"]) for lens in LENSES]
        for case in train
    ], dtype=torch.bool)
    if donors:
        graph_models = {"random_frozen": fit(train_inputs, labels, args.seed, frozen_backbone=True)}
        for name, path in donors.items():
            graph_models[name] = fit(train_inputs, labels, args.seed, load_checkpoint(path, VARIANT),
                                     frozen_backbone=True)
    else:
        graph_models = {
            "random_init": fit(train_inputs, labels, args.seed),
            "bbk_init": fit(train_inputs, labels, args.seed, load_checkpoint(args.checkpoint, VARIANT)),
        }

    models = {
        "deep_sets": fit(stack_set_inputs(train_sets), labels, args.seed, architecture=SetLensPolicy),
        "deep_sets_no_pairs": fit(stack_set_inputs(train_sets, without_pairs=True), labels, args.seed,
                                  architecture=SetLensPolicy),
    }

    held_out = cases["held_out"]
    test_inputs = stack_inputs(held_out)
    test_sets = final_candidate_sets(held_out)
    set_inputs = stack_set_inputs(test_sets)
    with torch.inference_mode():
        logits = {
            **{name: model(test_inputs) for name, model in graph_models.items()},
            "deep_sets": models["deep_sets"](set_inputs),
            "deep_sets_no_pairs": models["deep_sets_no_pairs"](stack_set_inputs(test_sets, without_pairs=True)),
        }
    if not all(values.isfinite().all() for values in logits.values()):
        raise ValueError("lens policy produced a non-finite held-out logit")

    observations = [case["observations"][-1] for case in held_out]
    available = [[lens for lens, allowed in zip(LENSES, row) if allowed] for row in set_inputs.eligible.tolist()]
    predictions = {"rule": [rule(observation, allowed) for observation, allowed in zip(observations, available)]}
    predictions.update({name: choices_for(values, set_inputs.eligible) for name, values in logits.items()})
    ungated = {"rule": [rule(observation) for observation in observations]}
    ungated.update({name: choices_for(values) for name, values in logits.items()})
    evaluated = assess(held_out, predictions)
    permutation = check_set_order(models["deep_sets"], test_sets, logits["deep_sets"], set_inputs.eligible, args.seed)
    provenance = {
        "fixtures_sha256": hashlib.sha256(args.fixtures.read_bytes()).hexdigest(),
        "seed": args.seed,
        "training_cases": len(train),
    }
    head = export_head(models["deep_sets"], train_sets, test_sets, logits["deep_sets"], evaluated,
                       permutation, provenance, args.head_output)
    report = {
        "version": 2,
        "task": "recommend the first supported lens or abstain",
        **provenance,
        "backbone_frozen": bool(donors),
        "torch": str(torch.__version__),
        "epochs": EPOCHS,
        "learning_rate": LEARNING_RATE,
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
            "Fixtures contain no prior lens sessions. Graph heads consume a schema graph "
            "and ordered aggregates. Deep Sets consumes the deployment profile's scoped "
            "field and pair sets, so the cross-architecture comparison includes input differences."
        ),
        "candidate_pair_evidence": {"train": pair_evidence(train_sets), "held_out": pair_evidence(test_sets)},
        "permutation_check": permutation,
        "head_export": head,
        "paired_graph_comparisons": paired_comparisons(evaluated["cases"], graph_models),
        "ungated_overall": assess(held_out, ungated)["overall"],
        **evaluated,
    }
    if donors:
        report["donor_checkpoints"] = {
            name: {"sha256": hashlib.sha256(path.read_bytes()).hexdigest()}
            for name, path in donors.items()
        }
    else:
        report["bbk_checkpoint_sha256"] = hashlib.sha256(args.checkpoint.read_bytes()).hexdigest()
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
