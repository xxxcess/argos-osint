#!/usr/bin/env python3
"""Compare decision heads on closed-loop sessions assembled from verified dataset scopes."""

import argparse
import hashlib
import json
import math
import random
import time
from collections import Counter, defaultdict
from functools import lru_cache
from pathlib import Path
from typing import NamedTuple

import torch
from torch import nn
from torch.nn import functional as F

from dataset_benchmark import (
    HISTORY_STEPS,
    MULTISCALE_NODE_INPUTS,
    OBSERVED_NODES,
    PRODUCTS,
    SERIES_SIGNALS,
    SERIES_SUMMARY_INPUTS,
    VARIANT,
    encode,
    load_cases,
    multiscale_nodes,
    read_candidate_sets,
    rule,
    summarize_series,
)
from decision_head import HEADS, DecisionHead
from runner import WIDTH, configure_torch, load_checkpoint


STOP, ADVANCE = 0, 4
ACTION_COUNT = ADVANCE + 1
BUDGET = 6
SCOPE_COUNT = 3
CHALLENGE_VARIANTS = ("composition-shift", "disjoint-overlap", "missing-holdout-class")
OUTCOMES = ("stop", "advance", "verified", "duplicate", "unsupported", "empty")
EVENT_WIDTH = ACTION_COUNT + len(OUTCOMES)
DATA_SEED = 42031
EPOCHS = 16
BATCH_SIZE = 64
LEARNING_RATE = 0.005
SWA_EPOCHS = 4
EARLY_STOP_WEIGHT = 0.35
INELIGIBLE_PENALTY = 0.25
LOAD_BALANCE_WEIGHT = 0.02
TIMED_STATES = 480
WARMUP_STATES = 24


class Scope(NamedTuple):
    identity: str
    observation: dict
    nodes: torch.Tensor
    adjacency: torch.Tensor
    eligible: tuple[bool, ...]
    receipts: tuple[str, ...]
    history: torch.Tensor | None = None
    history_length: int = 0


class Event(NamedTuple):
    scope: str
    action: int
    outcome: str


class State(NamedTuple):
    scope: int = 0
    events: tuple[Event, ...] = ()


class ActorInput(NamedTuple):
    nodes: torch.Tensor
    adjacency: torch.Tensor
    events: torch.Tensor
    progress: torch.Tensor
    checked: torch.Tensor
    eligible: torch.Tensor
    history: torch.Tensor
    history_length: torch.Tensor


def load_scope(case):
    snapshot = case["observations"][-1]
    receipts = {receipt["lens"]: receipt for receipt in case["receipts"]}
    if len(case["receipts"]) != len(PRODUCTS) or set(receipts) != set(PRODUCTS):
        raise ValueError("expected one production receipt per lens")
    if any(receipt["rows_read"] != snapshot["rows"] for receipt in receipts.values()):
        raise ValueError("receipt row scope differs from its observation")
    authored = set(case["expected_lenses"])
    if authored != set(case["verified_lenses"]) or len(authored) > 1:
        raise ValueError("expected at most one independently checked finding per scope")
    statuses = []
    for lens in PRODUCTS:
        receipt = receipts[lens]
        complete = all(receipt[stage] == "complete" for stage in ("analyzed", "verified", "published"))
        if lens in authored:
            if not complete or not any(
                finding["verification"] in {"observed", "inferred"}
                and (finding["denominator"] or 0) > 0
                and finding["evidence_rows"] > 0
                for finding in receipt["findings"]
            ):
                raise ValueError("a useful receipt needs verified source evidence")
            statuses.append("verified")
        else:
            statuses.append("empty" if complete else "unsupported")
    frame = encode(snapshot)
    eligible = tuple(entry["eligible"] for entry in read_candidate_sets(snapshot["candidate_sets"]))
    if any(status == "verified" and not available for status, available in zip(statuses, eligible)):
        raise ValueError("a credited finding must be reachable through preflight eligibility")
    return Scope(
        case["fixture_id"], snapshot, frame.nodes, frame.adjacency, eligible, tuple(statuses),
        frame.history, int(frame.history_length.item()),
    )


def source_seed(case):
    prefix = case["variant"] + "-"
    if not case["fixture_id"].startswith(prefix):
        raise ValueError("fixture IDs must carry a source seed")
    return int(case["fixture_id"][len(prefix):])


def assemble(cases):
    sources = defaultdict(list)
    for case in cases:
        sources[source_seed(case)].append(load_scope(case))
    sessions = []
    for seed, scopes in sorted(sources.items()):
        rng = random.Random(seed)
        scopes.sort(key=lambda scope: scope.identity)
        useful = [scope for scope in scopes if "verified" in scope.receipts]
        other = [scope for scope in scopes if "verified" not in scope.receipts]
        for count in (0, 1, 1, 1, 2, 2, 2, 3):
            episode = rng.sample(useful, count) + rng.sample(other, SCOPE_COUNT - count)
            rng.shuffle(episode)
            sessions.append(tuple(episode))
        # Revisiting an earlier scope must retain its evidence and deduplicate by identity.
        first = rng.choice(useful)
        sessions.append((first, rng.choice(useful), first))
    return sessions, frozenset(sources)


def challenge_sessions(cases):
    by_source = defaultdict(dict)
    for case in cases:
        variant = case["variant"]
        if variant in CHALLENGE_VARIANTS:
            seed = source_seed(case)
            by_source[seed][variant] = load_scope(case)
    sessions = []
    for seed, scopes in sorted(by_source.items()):
        if set(scopes) != set(CHALLENGE_VARIANTS):
            raise ValueError("each challenge source requires the same three pattern scopes")
        episode = [scopes[variant] for variant in CHALLENGE_VARIANTS]
        # Test each position equally without sharing a fixture identifier with the policy.
        start = seed % len(episode)
        sessions.append(tuple(episode[start:] + episode[:start]))
    return sessions


def session_splits(cases):
    if any(case["variant"] in CHALLENGE_VARIANTS for case in cases["train"]):
        raise ValueError("challenge templates must appear only in the held-out split")
    if set(map(source_seed, cases["train"])) & set(map(source_seed, cases["held_out"])):
        raise ValueError("dataset source seeds overlap between splits")
    training = assemble(cases["train"])
    held_out = assemble([case for case in cases["held_out"] if case["variant"] not in CHALLENGE_VARIANTS])
    return training, held_out, challenge_sessions(cases["held_out"])


def seen_findings(events):
    return frozenset((event.scope, event.action) for event in events if event.outcome == "verified")


def eligible_actions(session, index):
    return (True, *session[index].eligible, index + 1 < len(session))


def actor_input(scope, state, eligible):
    # The adapter receives only the visible scope and committed history.
    events = torch.zeros(BUDGET, EVENT_WIDTH)
    checked = torch.zeros(ACTION_COUNT, 2)
    for row, event in enumerate(state.events, start=BUDGET - len(state.events)):
        events[row, event.action] = 1
        events[row, ACTION_COUNT + OUTCOMES.index(event.outcome)] = 1
        if event.scope == scope.identity and 0 < event.action < ADVANCE:
            checked[event.action, 0] = 1
            if event.outcome in ("verified", "duplicate"):
                checked[event.action, 1] = 1
    progress = torch.tensor(
        [(BUDGET - len(state.events)) / BUDGET, state.scope / (SCOPE_COUNT - 1),
         len(seen_findings(state.events)) / SCOPE_COUNT],
    )
    history = scope.history if scope.history is not None else torch.zeros(HISTORY_STEPS, SERIES_SIGNALS)
    history_length = torch.tensor(scope.history_length, dtype=torch.long)
    return ActorInput(
        scope.nodes, scope.adjacency, events, progress, checked, torch.tensor(eligible),
        history, history_length,
    )


def transition(session, state, action):
    if len(state.events) >= BUDGET or (state.events and state.events[-1].action == STOP):
        raise ValueError("decision after the session ended")
    if not 0 <= action < ACTION_COUNT or not eligible_actions(session, state.scope)[action]:
        raise ValueError("ineligible analysis action")
    scope = session[state.scope]
    if action == STOP:
        outcome = "stop"
    elif action == ADVANCE:
        outcome = "advance"
    else:
        outcome = scope.receipts[action - 1]
        if outcome == "verified" and (scope.identity, action) in seen_findings(state.events):
            outcome = "duplicate"
    return State(state.scope + int(action == ADVANCE), (*state.events, Event(scope.identity, action, outcome)))


def oracle(session):
    """Compute training labels and a held-out ceiling with private receipt outcomes."""
    gains = [
        tuple((scope.identity, action) for action, status in enumerate(scope.receipts, 1) if status == "verified")
        for scope in session
    ]

    @lru_cache(maxsize=None)
    def choices(index, remaining, seen):
        # Maximize distinct findings, then use fewer actions to collect them.
        values = {STOP: (0, 0)}
        if remaining:
            if index + 1 < len(session):
                value, neg_steps, _ = choices(index + 1, remaining - 1, seen)
                values[ADVANCE] = (value, neg_steps - 1)
            for key in gains[index]:
                if key not in seen:
                    value, neg_steps, _ = choices(index, remaining - 1, seen | {key})
                    values[key[1]] = (value + 1, neg_steps - 1)
        best = max(values.values())
        return (*best, tuple(action for action, value in values.items() if value == best))

    def label(state):
        return choices(state.scope, BUDGET - len(state.events), seen_findings(state.events))

    return label


def stack(inputs):
    return ActorInput(*(torch.stack(values) for values in zip(*inputs)))


def training_examples(sessions, seed):
    rng = random.Random(seed)
    examples, labels = [], []
    for session in sessions:
        teacher = oracle(session)
        for noisy in (False, True, True):
            state = State()
            for _ in range(BUDGET):
                eligible = eligible_actions(session, state.scope)
                _, _, actions = teacher(state)
                examples.append(actor_input(session[state.scope], state, eligible))
                labels.append([action in actions for action in range(ACTION_COUNT)])
                if noisy and rng.random() < 0.35:
                    action = rng.choice([i for i, visible in enumerate(eligible) if visible])
                else:
                    action = rng.choice(actions)
                state = transition(session, state, action)
                if action == STOP:
                    break
    return stack(examples), torch.tensor(labels)


class SessionPolicy(nn.Module):
    def __init__(self, donor, kind):
        super().__init__()
        self.graph = donor.graph.requires_grad_(False)
        self.temporal = donor.temporal.requires_grad_(False)
        self.nodes = nn.Linear(MULTISCALE_NODE_INPUTS, WIDTH)
        self.node_skip = nn.Linear(WIDTH, WIDTH, bias=False)
        self.skip_gate = nn.Parameter(torch.zeros(WIDTH))
        self.series_summary = nn.Sequential(
            nn.Linear(SERIES_SUMMARY_INPUTS, WIDTH),
            nn.SiLU(),
            nn.Linear(WIDTH, WIDTH),
        )
        self.receipts = nn.Linear(EVENT_WIDTH, WIDTH, bias=True)
        self.progress = nn.Linear(3, WIDTH)
        self.checked = nn.Linear(3, WIDTH, bias=False)
        self.context = nn.Linear(2 * WIDTH, WIDTH, bias=False)
        self.advance = nn.Parameter(torch.zeros(WIDTH))
        self.current_norm = nn.LayerNorm(WIDTH)
        self.memory_norm = nn.LayerNorm(WIDTH)
        self.candidate_norm = nn.LayerNorm(WIDTH)
        self.head = DecisionHead(kind)

    def forward(self, observed):
        raw_nodes = F.silu(self.nodes(multiscale_nodes(observed.nodes)))
        nodes = raw_nodes
        for layer in self.graph:
            nodes = layer(nodes, observed.adjacency)
        nodes = nodes + torch.tanh(self.skip_gate) * self.node_skip(raw_nodes)
        temporal, _ = self.temporal(self.receipts(observed.events), None)
        current = nodes[:, 0]
        summary_features, has_history = summarize_series(observed.history, observed.history_length)
        current = current + self.series_summary(summary_features) * has_history
        memory = self.context(temporal[:, -1]) + self.progress(observed.progress)
        current = self.current_norm(current)
        memory = self.memory_norm(memory)
        route = torch.cat((current, memory), dim=-1)
        context = (current + memory)[:, None]
        advance = self.advance.expand(len(nodes), 1, WIDTH)
        candidates = torch.cat((nodes[:, OBSERVED_NODES:], advance), dim=1)
        candidate_status = torch.cat((observed.checked, observed.eligible.float().unsqueeze(-1)), dim=-1)
        candidates = self.candidate_norm(candidates + self.checked(candidate_status))
        features = torch.cat((context.expand_as(candidates), candidates, context * candidates), dim=-1)
        return self.head(features, route), route


def fit(kind, checkpoint, inputs, labels, seed):
    torch.manual_seed(seed)
    model = SessionPolicy(load_checkpoint(checkpoint, VARIANT), kind)
    parameters = [parameter for parameter in model.parameters() if parameter.requires_grad]
    optimizer = torch.optim.AdamW(parameters, lr=LEARNING_RATE, weight_decay=0.01)
    total_steps = max(1, EPOCHS * math.ceil(len(labels) / BATCH_SIZE))
    scheduler = torch.optim.lr_scheduler.CosineAnnealingLR(
        optimizer, T_max=total_steps, eta_min=LEARNING_RATE * 0.05,
    )
    schedule = torch.Generator().manual_seed(seed)
    swa_state = None
    swa_count = 0
    for epoch in range(EPOCHS):
        for indices in torch.randperm(len(labels), generator=schedule).split(BATCH_SIZE):
            batch = ActorInput(*(value.index_select(0, indices) for value in inputs))
            scores, route = model(batch)
            expected = labels.index_select(0, indices)
            logp = F.log_softmax(scores, dim=-1)
            per_example = -logp.masked_fill(~expected, -torch.inf).logsumexp(dim=-1)
            # Under partial observability, a clairvoyant early STOP when ADVANCE is still
            # eligible and >= 2 slots remain forfeits unseen-scope findings.
            early_stop = (
                expected[:, STOP]
                & ~expected[:, ADVANCE]
                & batch.eligible[:, ADVANCE]
                & (batch.progress[:, 0] > (1.5 / BUDGET))
            )
            weights = torch.where(
                early_stop, torch.full_like(per_example, EARLY_STOP_WEIGHT), torch.ones_like(per_example),
            )
            loss = (per_example * weights).sum() / weights.sum().clamp_min(1.0)
            ineligible = ~batch.eligible
            if ineligible.any():
                loss = loss + INELIGIBLE_PENALTY * (logp.exp() * ineligible.float()).sum(dim=-1).mean()
            if model.head.router is not None:
                router_probs = model.head.router(route).softmax(dim=-1)
                expert_fraction = F.one_hot(
                    router_probs.argmax(dim=-1), router_probs.size(-1),
                ).float().mean(dim=0)
                loss = loss + LOAD_BALANCE_WEIGHT * router_probs.size(-1) * (
                    expert_fraction * router_probs.mean(dim=0)
                ).sum()
            if not torch.isfinite(loss):
                raise ValueError("non-finite dataset action loss")
            optimizer.zero_grad(set_to_none=True)
            loss.backward()
            nn.utils.clip_grad_norm_(parameters, 1.0, error_if_nonfinite=True)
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


def select(scores, eligible):
    return scores.masked_fill(~eligible, -torch.inf).argmax(dim=-1)


def rule_action(scope, state, eligible):
    checked = {(event.scope, event.action) for event in state.events}
    remaining = [lens for action, lens in enumerate(PRODUCTS, 1)
                 if eligible[action] and (scope.identity, action) not in checked]
    choice = rule(scope.observation, remaining)
    if choice in PRODUCTS:
        return PRODUCTS.index(choice) + 1
    return ADVANCE if eligible[ADVANCE] and len(state.events) + 1 < BUDGET else STOP


@torch.inference_mode()
def evaluate(sessions, model=None):
    totals = Counter()
    top_experts, routed_experts = Counter(), Counter()
    for session in sessions:
        state = State()
        for _ in range(BUDGET):
            scope = session[state.scope]
            eligible = eligible_actions(session, state.scope)
            if model is None:
                action = rule_action(scope, state, eligible)
            else:
                observed = stack([actor_input(scope, state, eligible)])
                scores, context = model(observed)
                raw = scores.argmax(dim=-1).item()
                totals["blocked_proposals"] += not eligible[raw]
                action = select(scores, observed.eligible).item()
                routing = model.head.routing(context)
                if routing is not None:
                    indices, _ = routing
                    chosen = indices[0].tolist()
                    top_experts[chosen[0]] += 1
                    routed_experts.update(chosen)
            before = state.scope
            state = transition(session, state, action)
            outcome = state.events[-1].outcome
            totals[outcome] += 1
            totals[f"scope_{before}_findings"] += outcome == "verified"
            if action == STOP:
                break
        totals["actual_decisions"] += len(state.events)
        totals["sessions_with_multiple_findings"] += len(seen_findings(state.events)) >= 2
        totals["budget_exhausted"] += len(state.events) == BUDGET and action != STOP
    budgeted = len(sessions) * BUDGET
    report = {
        "actual_decisions": totals["actual_decisions"],
        "budgeted_steps": budgeted,
        "verified_findings": totals["verified"],
        "verified_per_budgeted_step": totals["verified"] / budgeted,
        "verified_per_actual_step": totals["verified"] / totals["actual_decisions"],
        "findings_after_scope_advance": sum(totals[f"scope_{i}_findings"] for i in range(1, SCOPE_COUNT)),
        "verified_findings_by_scope": [totals[f"scope_{i}_findings"] for i in range(SCOPE_COUNT)],
        "sessions_with_multiple_findings": totals["sessions_with_multiple_findings"],
        "duplicate_findings": totals["duplicate"],
        "blocked_proposals": totals["blocked_proposals"],
        "unsupported_executions": totals["unsupported"],
        "completed_without_useful_findings": totals["empty"],
        "stops": totals["stop"],
        "advances": totals["advance"],
        "budget_exhausted": totals["budget_exhausted"],
    }
    if model is not None:
        report["head_parameters"] = sum(parameter.numel() for parameter in model.head.parameters())
        report["trainable_parameters"] = sum(p.numel() for p in model.parameters() if p.requires_grad)
    if top_experts:
        report["top_expert_counts"] = [top_experts[i] for i in range(3)]
        report["routed_expert_counts"] = [routed_experts[i] for i in range(3)]
    return report


def timing_inputs(sessions):
    for session in sessions:
        state = State()
        teacher = oracle(session)
        for _ in range(BUDGET):
            eligible = eligible_actions(session, state.scope)
            yield stack([actor_input(session[state.scope], state, eligible)])
            action = teacher(state)[2][0]
            if action == STOP:
                break
            state = transition(session, state, action)


@torch.inference_mode()
def time_models(models, sessions):
    traces = list(timing_inputs(sessions))
    order = list(models)
    for i in range(WARMUP_STATES):
        observed = traces[i % len(traces)]
        for model in models.values():
            select(model(observed)[0], observed.eligible).item()
    samples = defaultdict(list)
    for i in range(TIMED_STATES):
        observed = traces[i % len(traces)]
        offset = i % len(order)
        for kind in order[offset:] + order[:offset]:
            start = time.perf_counter_ns()
            select(models[kind](observed)[0], observed.eligible).item()
            samples[kind].append(time.perf_counter_ns() - start)
    rank = math.ceil(0.95 * TIMED_STATES) - 1
    return {kind: sorted(values)[rank] / 1e6 for kind, values in samples.items()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fixtures", required=True, type=Path)
    parser.add_argument("--checkpoint", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--seed", default=42, type=int)
    args = parser.parse_args()

    configure_torch()
    cases = load_cases(args.fixtures)
    (train_sessions, train_sources), (test_sessions, test_sources), challenges = session_splits(cases)
    inputs, labels = training_examples(train_sessions, DATA_SEED)
    models = {kind: fit(kind, args.checkpoint, inputs, labels, args.seed) for kind in HEADS}
    timings = time_models(models, test_sessions)
    policies = {kind: {**evaluate(test_sessions, model), "p95_cpu_ms": timings[kind]}
                for kind, model in models.items()}
    policies["rule"] = evaluate(test_sessions)
    challenge_report = None
    if challenges:
        challenge_report = {
            "patterns": CHALLENGE_VARIANTS,
            "sessions": len(challenges),
            "available_verified_findings": sum(oracle(session)(State())[0] for session in challenges),
            "policies": {"rule": evaluate(challenges), **{
                kind: evaluate(challenges, model) for kind, model in models.items()
            }},
        }
    report = {
        "fixtures_sha256": hashlib.sha256(args.fixtures.read_bytes()).hexdigest(),
        "checkpoint_sha256": hashlib.sha256(args.checkpoint.read_bytes()).hexdigest(),
        "seed": args.seed,
        "data_seed": DATA_SEED,
        "training_sessions": len(train_sessions),
        "training_source_seeds": sorted(train_sources),
        "training_decisions": len(labels),
        "epochs": EPOCHS,
        "optimizer_steps": EPOCHS * math.ceil(len(labels) / BATCH_SIZE),
        "held_out_sessions": len(test_sessions),
        "held_out_source_seeds": sorted(test_sources),
        "budget_per_session": BUDGET,
        "timed_decisions_per_head": TIMED_STATES,
        "available_verified_findings": sum(oracle(session)(State())[0] for session in test_sessions),
        "policies": policies,
        "held_out_challenges": challenge_report,
        "limitations": [
            "Sessions assemble synthetic scopes from shared fixture templates with disjoint source seeds.",
            "The offline teacher uses private receipt outcomes for labels only.",
            "Lens execution replays independently production-verified receipts for the selected scope.",
            "The dataset heads reuse the same frozen BBK graph and temporal weights.",
            "CPU p95 times ranking, eligibility masking and selection on shared pre-encoded batch-one inputs.",
        ],
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
