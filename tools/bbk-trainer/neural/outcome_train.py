#!/usr/bin/env python3
"""Fine-tune the combined BBK policy from game outcomes in the training split."""

import argparse
import json
import math
import random
import subprocess
import sys
import tempfile
import time
from collections import Counter, defaultdict
from dataclasses import dataclass
from pathlib import Path

import torch
from torch import nn
from torch.nn import functional as F

from features import Frame, build_frame
from runner import (
    ROLLOUT_TEMPERATURE,
    batches,
    configure_torch,
    load_checkpoint,
    save_checkpoint,
    sequence_logits,
    unit_key,
)


VARIANT = "cnn-gnn-gru-tcn"
RETURNS = {"gnn_win": 1.0, "planner_win": -1.0, "draw": 0.0, "truncated": 0.0}
EPOCHS = 2
LEARNING_RATE = 0.0001
CLIP = 0.2
ENTROPY_WEIGHT = 0.01
BEHAVIOR_TOLERANCE = 1e-4
MODE_SUITES = {
    "classic-control": ("classic", "control"),
    "classic-discovery": ("classic", "discovery"),
    "all": ("classic", "control", "discovery"),
}


@dataclass
class Rollouts:
    frames: Frame
    labels: torch.Tensor
    behavior_logp: torch.Tensor
    advantages: torch.Tensor
    sequences: dict
    outcomes: list


def center_returns(outcomes):
    grouped = defaultdict(Counter)
    for group, result in outcomes.values():
        grouped[group][result] += 1
    baselines = {
        group: sum(RETURNS[result] * count for result, count in counts.items()) / sum(counts.values())
        for group, counts in grouped.items()
    }
    advantages = {game: RETURNS[result] - baselines[group] for game, (group, result) in outcomes.items()}
    summary = [
        {
            "mode": group[0],
            "neural_seat": group[1],
            **{result: counts[result] for result in RETURNS},
            "mean_return": baselines[group],
        }
        for group, counts in sorted(grouped.items())
    ]
    return advantages, summary


def load_rollouts(path, pairs, mode_suite="classic-control"):
    modes = MODE_SUITES[mode_suite]
    sequences, outcomes, identities = defaultdict(list), {}, {}
    frames, labels, old_logp, games = [], [], [], []
    with path.open(encoding="utf-8") as source:
        for line in source:
            row = json.loads(line)
            game = row["game"]
            if game != len(outcomes):
                raise ValueError("rollout games must be contiguous and end with one outcome")
            if row["event"] == "outcome":
                group = row["mode"], row["neural_seat"]
                mode = modes[(game // 2) % len(modes)]
                seat = ("P1", "P2")[game % 2]
                if group != identities.get(game) or group != (mode, seat) or row["result"] not in RETURNS:
                    raise ValueError("rollout outcome does not match the observed game, mode, and seat")
                outcomes[game] = group, row["result"]
                continue
            if row["event"] != "decision" or "teacher" in row:
                raise ValueError("outcome fine-tuning expects sampled decisions without teacher labels")
            observation = row["observation"]
            group = observation["board"]["mode"], observation["unit"]["team"]
            if identities.setdefault(game, group) != group:
                raise ValueError("a rollout mixed both players' observations")
            count = len(row["actions"])
            action, logp = row["selected"], row["log_probability"]
            if not 0 <= action < count or not math.isfinite(logp) or logp > 0:
                raise ValueError("rollout has an illegal action or invalid behavior probability")
            frames.append(build_frame(row))
            informative = count > 1 and not row.get("forced", False)
            labels.append(action if informative else -1)
            old_logp.append(logp)
            games.append(game)
            sequences[unit_key(row)].append(len(frames))
    if len(outcomes) != 2 * pairs or set(identities) != set(outcomes):
        raise ValueError("rollout is missing paired games or terminal outcomes")
    if not any(label >= 0 for label in labels):
        raise ValueError("rollout has no sampled choices to optimize")

    advantages, summary = center_returns(outcomes)
    packed = Frame(*(torch.stack((torch.zeros_like(items[0]), *items)) for items in zip(*frames)))
    return Rollouts(
        packed,
        torch.tensor([-1, *labels]),
        torch.tensor([0.0, *old_logp]),
        torch.tensor([0.0, *(advantages[game] for game in games)]),
        sequences,
        summary,
    )


def rollout_chunks(policy, rollouts, groups):
    for indices, logits in sequence_logits(policy, rollouts.frames, groups):
        labels = rollouts.labels[indices]
        keep = labels >= 0
        if keep.any():
            yield logits[keep], labels[keep], rollouts.behavior_logp[indices][keep], rollouts.advantages[indices][keep]


def action_log_probs(logits, labels):
    all_logp = F.log_softmax(logits / ROLLOUT_TEMPERATURE, dim=-1)
    selected_logp = all_logp.gather(1, labels[:, None]).squeeze(1)
    return selected_logp, all_logp


def clipped_loss(logits, labels, behavior_logp, advantages):
    selected, logp = action_log_probs(logits, labels)
    log_ratio = selected - behavior_logp
    ratio = log_ratio.exp()
    entropy = -(logp.exp() * logp).sum(dim=1).mean()
    surrogate = torch.minimum(ratio * advantages, ratio.clamp(1 - CLIP, 1 + CLIP) * advantages)
    objective = -surrogate.mean() - ENTROPY_WEIGHT * entropy
    return objective, {
        "entropy": entropy.detach().item(),
        "approx_kl": ((ratio - 1) - log_ratio).detach().mean().item(),
        "clip_fraction": ((ratio - 1).abs() > CLIP).float().mean().item(),
    }


@torch.inference_mode()
def verify_behavior(policy, rollouts, groups):
    maximum_error = 0.0
    for logits, labels, recorded, _ in rollout_chunks(policy, rollouts, groups):
        selected, _ = action_log_probs(logits, labels)
        error = (selected - recorded).abs().max().item()
        if not math.isfinite(error) or error > BEHAVIOR_TOLERANCE:
            raise ValueError(f"rollout behavior log-probability replay mismatch ({error:.6g})")
        maximum_error = max(maximum_error, error)
    return maximum_error


def train_epoch(policy, rollouts, groups, optimizer):
    totals, decisions, steps = Counter(), 0, 0
    for logits, labels, recorded, advantages in rollout_chunks(policy, rollouts, groups):
        loss, metrics = clipped_loss(logits, labels, recorded, advantages)
        if not torch.isfinite(loss):
            raise ValueError("the outcome optimizer produced a non-finite loss")
        optimizer.zero_grad(set_to_none=True)
        loss.backward()
        nn.utils.clip_grad_norm_(policy.parameters(), 1.0, error_if_nonfinite=True)
        optimizer.step()
        decisions += labels.numel()
        steps += 1
        for name, value in {"loss": loss.detach().item(), **metrics}.items():
            totals[name] += value * labels.numel()
    return {"optimizer_steps": steps, **{name: value / decisions for name, value in totals.items()}}


def collect_rollouts(trainer, seed, pairs, checkpoint, output, mode_suite):
    worker = Path(__file__).resolve().with_name("runner.py")
    with output.open("w", encoding="utf-8") as stream:
        subprocess.run(
            [str(trainer), "rollout-neural", "--pairs", str(pairs), "--seed", str(seed),
             "--mode-suite", mode_suite,
             "--variant", VARIANT, "--python", sys.executable, "--worker", str(worker),
             "--checkpoint", str(checkpoint)],
            stdout=stream,
            check=True,
        )


def run(args):
    start_time = time.monotonic()
    torch.manual_seed(args.seed)
    policy = load_checkpoint(args.checkpoint, VARIANT)
    initial = nn.utils.parameters_to_vector(policy.parameters()).detach()
    optimizer = torch.optim.AdamW(policy.parameters(), lr=LEARNING_RATE)
    rng = random.Random(args.seed)
    rounds = []
    with tempfile.TemporaryDirectory(prefix="bbk-outcome-") as directory:
        staged = Path(directory)
        behavior_checkpoint = staged / "behavior.pt"
        log = staged / "rollout.jsonl"
        for round_number in range(args.rounds):
            seed = (args.seed + round_number) % (1 << 64)
            print(f"BBK outcome round {round_number + 1}/{args.rounds}, rollout seed {seed}", file=sys.stderr)
            save_checkpoint(policy, behavior_checkpoint, VARIANT)
            collect_rollouts(args.trainer, seed, args.pairs, behavior_checkpoint, log, args.mode_suite)
            rollouts = load_rollouts(log, args.pairs, args.mode_suite)
            replay_error = verify_behavior(policy, rollouts, batches(rollouts.sequences, rng))
            epochs = [
                train_epoch(policy, rollouts, batches(rollouts.sequences, rng), optimizer)
                for _ in range(EPOCHS)
            ]
            rounds.append({
                "round": round_number + 1,
                "seed": seed,
                "games": 2 * args.pairs,
                "rollout_records": rollouts.labels.numel() - 1,
                "training_decisions": (rollouts.labels >= 0).sum().item(),
                "max_behavior_logp_error": replay_error,
                "outcomes": rollouts.outcomes,
                "epochs": epochs,
            })
            del rollouts

    delta = nn.utils.parameters_to_vector(policy.parameters()).detach() - initial
    save_checkpoint(policy, args.output, VARIANT)
    print(json.dumps({
        "variant": VARIANT,
        "seed": args.seed,
        "mode_suite": args.mode_suite,
        "rollout_pairs": args.pairs,
        "rollout_temperature": ROLLOUT_TEMPERATURE,
        "epochs_per_round": EPOCHS,
        "learning_rate": LEARNING_RATE,
        "clip": CLIP,
        "entropy_weight": ENTROPY_WEIGHT,
        "rounds": rounds,
        "optimizer_steps": sum(epoch["optimizer_steps"] for round_ in rounds for epoch in round_["epochs"]),
        "parameter_delta_l2": delta.norm().item(),
        "training_seconds": time.monotonic() - start_time,
    }, allow_nan=False))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--trainer", type=Path, required=True)
    parser.add_argument("--checkpoint", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--rounds", type=int, default=4, choices=range(1, 17), metavar="[1..16]")
    parser.add_argument("--pairs", type=int, default=48, choices=range(1, 257), metavar="[1..256]")
    parser.add_argument("--seed", type=int, default=17319)
    parser.add_argument("--mode-suite", choices=MODE_SUITES, default="classic-control")
    args = parser.parse_args()

    configure_torch()
    run(args)


if __name__ == "__main__":
    main()
