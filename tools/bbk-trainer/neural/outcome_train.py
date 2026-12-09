#!/usr/bin/env python3
"""Fine-tune the combined BBK policy from game outcomes in the training split."""

import argparse
import hashlib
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
    VALUE_FEATURES,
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
CENTRAL_FEATURES = 16
VALUE_WEIGHT = 0.5
VALUE_LEARNING_RATE = 0.001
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
    returns: torch.Tensor
    critic_states: torch.Tensor | None
    sequences: dict
    outcomes: list
    available_decisions: int


class ValueHead(nn.Module):
    def __init__(self, centralized=False):
        super().__init__()
        inputs = VALUE_FEATURES + (CENTRAL_FEATURES if centralized else 0)
        self.layers = nn.Sequential(nn.Linear(inputs, 32), nn.SiLU(), nn.Linear(32, 1))

    def forward(self, observed, critic_state=None):
        # Privileged inputs can change credit assignment through the value
        # estimate. The critic has its own parameters and no actor gradient.
        features = observed.detach()
        if critic_state is not None:
            features = torch.cat((features, critic_state), dim=-1)
        return self.layers(features).squeeze(-1).tanh()


def center_returns(outcomes, returns=RETURNS):
    grouped = defaultdict(Counter)
    for group, result in outcomes.values():
        grouped[group][result] += 1
    baselines = {
        group: sum(returns[result] * count for result, count in counts.items()) / sum(counts.values())
        for group, counts in grouped.items()
    }
    advantages = {game: returns[result] - baselines[group] for game, (group, result) in outcomes.items()}
    summary = [
        {
            "mode": group[0],
            "neural_seat": group[1],
            **{result: counts[result] for result in returns},
            "mean_return": baselines[group],
        }
        for group, counts in sorted(grouped.items())
    ]
    return advantages, summary


def cap_decisions(labels, games, outcomes, sizes, budget, seed):
    eligible = {(*group, sizes[game]): [] for game, (group, _) in outcomes.items()}
    for index, (label, game) in enumerate(zip(labels, games)):
        if label >= 0:
            eligible[(*outcomes[game][0], sizes[game])].append(index)
    quota, remainder = divmod(budget, len(eligible))
    if not quota or remainder:
        raise ValueError("decision budget must divide evenly across the mode, seat and roster strata")
    rng = random.Random(seed)
    kept = set()
    for stratum, candidates in sorted(eligible.items()):
        if len(candidates) < quota:
            raise ValueError(f"decision budget requires {quota} choices in {stratum}, got {len(candidates)}")
        kept.update(rng.sample(candidates, quota))
    return [label if index in kept else -1 for index, label in enumerate(labels)]


def load_rollouts(path, pairs, mode_suite="classic-control", *, opponent=False, squads=False,
                  centralized=False, budget=None, seed=0):
    modes = MODE_SUITES[mode_suite]
    returns = dict(RETURNS)
    if opponent:
        returns["opponent_win"] = returns.pop("planner_win")
    sequences, outcomes, identities = defaultdict(list), {}, {}
    frames, labels, old_logp, games = [], [], [], []
    sizes, critic_states = {}, []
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
                if group != identities.get(game) or group != (mode, seat) or row["result"] not in returns:
                    raise ValueError("rollout outcome does not match the observed game, mode, and seat")
                size = row.get("squad_size", 0)
                if squads and (size not in (2, 3) or game % 2 and size != sizes[game - 1]):
                    raise ValueError("rollout squad size does not match the paired schedule")
                sizes[game] = size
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
            if centralized:
                state = row.get("critic_state")
                if (not isinstance(state, list) or len(state) != CENTRAL_FEATURES
                        or not all(type(value) in (float, int) and 0 <= value <= 1 for value in state)):
                    raise ValueError("rollout has an invalid centralized critic state")
                critic_states.append(state)
            elif "critic_state" in row:
                raise ValueError("critic state requires a centralized critic run")
            frames.append(build_frame(row))
            informative = count > 1 and not row.get("forced", False)
            labels.append(action if informative else -1)
            old_logp.append(logp)
            games.append(game)
            sequences[unit_key(row)].append(len(frames))
    if len(outcomes) != 2 * pairs or set(identities) != set(outcomes):
        raise ValueError("rollout is missing paired games or terminal outcomes")
    if squads:
        counts = Counter((*group, sizes[game]) for game, (group, _) in outcomes.items())
        if len(counts) != 4 * len(modes) or set(counts.values()) != {pairs // (2 * len(modes))}:
            raise ValueError("rollout does not balance both squad sizes across modes and seats")
    available = sum(label >= 0 for label in labels)
    if not available:
        raise ValueError("rollout has no sampled choices to optimize")
    if budget is not None:
        labels = cap_decisions(labels, games, outcomes, sizes, budget, seed)

    advantages, summary = center_returns(outcomes, returns)
    packed = Frame(*(torch.stack((torch.zeros_like(items[0]), *items)) for items in zip(*frames)))
    return Rollouts(
        frames=packed,
        labels=torch.tensor([-1, *labels]),
        behavior_logp=torch.tensor([0.0, *old_logp]),
        advantages=torch.tensor([0.0, *(advantages[game] for game in games)]),
        returns=torch.tensor([0.0, *(returns[outcomes[game][1]] for game in games)]),
        critic_states=torch.tensor([[0.0] * CENTRAL_FEATURES, *critic_states]) if centralized else None,
        sequences=sequences,
        outcomes=summary,
        available_decisions=available,
    )


def rollout_chunks(policy, rollouts, groups, *, with_value_features):
    for indices, logits, *features in sequence_logits(
        policy, rollouts.frames, groups, with_value_features=with_value_features,
    ):
        keep = rollouts.labels[indices] >= 0
        if keep.any():
            yield indices[keep], logits[keep], features[0][keep] if features else None


def values_for(value_head, rollouts, indices, features):
    state = rollouts.critic_states[indices] if rollouts.critic_states is not None else None
    return value_head(features, state)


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
def verify_behavior(policy, rollouts, groups, value_head=None):
    maximum_error = 0.0
    for indices, logits, features in rollout_chunks(
        policy, rollouts, groups, with_value_features=value_head is not None,
    ):
        selected, _ = action_log_probs(logits, rollouts.labels[indices])
        error = (selected - rollouts.behavior_logp[indices]).abs().max().item()
        if not math.isfinite(error) or error > BEHAVIOR_TOLERANCE:
            raise ValueError(f"rollout behavior log-probability replay mismatch ({error:.6g})")
        maximum_error = max(maximum_error, error)
        if value_head is not None:
            # Freeze the behavior round's estimates for every optimization pass.
            rollouts.advantages[indices] = rollouts.returns[indices] - values_for(
                value_head, rollouts, indices, features,
            )
    return maximum_error


def train_epoch(policy, rollouts, groups, optimizer, value_head=None, *, fixed_budget=None):
    totals, decisions, steps = Counter(), 0, 0
    parameters = [parameter for group in optimizer.param_groups for parameter in group["params"]]
    optimizer.zero_grad(set_to_none=True)
    for indices, logits, features in rollout_chunks(
        policy, rollouts, groups, with_value_features=value_head is not None,
    ):
        loss, metrics = clipped_loss(logits, rollouts.labels[indices], rollouts.behavior_logp[indices],
                                     rollouts.advantages[indices])
        if value_head is not None:
            value_loss = F.mse_loss(values_for(value_head, rollouts, indices, features), rollouts.returns[indices])
            loss = loss + VALUE_WEIGHT * value_loss
            metrics["value_loss"] = value_loss.detach().item()
        if not torch.isfinite(loss):
            raise ValueError("the outcome optimizer produced a non-finite loss")
        count = indices.numel()
        if fixed_budget is None:
            loss.backward()
            nn.utils.clip_grad_norm_(parameters, 1.0, error_if_nonfinite=True)
            optimizer.step()
            optimizer.zero_grad(set_to_none=True)
            steps += 1
        else:
            # A matched budget gets the same number of updates even when
            # curriculum changes the number or length of recurrent chunks.
            (loss * (count / fixed_budget)).backward()
        decisions += count
        for name, value in {"loss": loss.detach().item(), **metrics}.items():
            totals[name] += value * count
    if fixed_budget is not None:
        if decisions != fixed_budget:
            raise ValueError(f"scored {decisions} decisions, expected {fixed_budget}")
        nn.utils.clip_grad_norm_(parameters, 1.0, error_if_nonfinite=True)
        optimizer.step()
        steps = 1
    return {"optimizer_steps": steps, **{name: value / decisions for name, value in totals.items()}}


def collect_rollouts(trainer, seed, pairs, checkpoint, output, mode_suite, *, opponent, squads, centralized):
    worker = Path(__file__).resolve().with_name("runner.py")
    command = [str(trainer), "rollout-neural", "--pairs", str(pairs), "--seed", str(seed),
               "--mode-suite", mode_suite, "--variant", VARIANT, "--python", sys.executable,
               "--worker", str(worker), "--checkpoint", str(checkpoint)]
    if opponent is not None:
        command.extend(("--opponent-checkpoint", str(opponent)))
    if squads:
        command.append("--squads")
    if centralized:
        command.append("--centralized-critic")
    with output.open("w", encoding="utf-8") as stream:
        subprocess.run(command, stdout=stream, check=True)


def run(args):
    start_time = time.monotonic()
    torch.manual_seed(args.seed)
    starting_sha = hashlib.sha256(args.checkpoint.read_bytes()).hexdigest()
    policy = load_checkpoint(args.checkpoint, VARIANT)
    initial = nn.utils.parameters_to_vector(policy.parameters()).detach()
    centralized = args.critic == "centralized"
    value_head = None if args.critic == "mean-return" else ValueHead(centralized)
    groups = [{"params": policy.parameters()}]
    if value_head is not None:
        initial_value = nn.utils.parameters_to_vector(value_head.parameters()).detach()
        groups.append({"params": value_head.parameters(), "lr": VALUE_LEARNING_RATE})
    optimizer = torch.optim.AdamW(groups, lr=LEARNING_RATE)
    rng = random.Random(args.seed)
    rounds = []
    with tempfile.TemporaryDirectory(prefix="bbk-outcome-") as directory:
        staged = Path(directory)
        behavior_checkpoint = staged / "behavior.pt"
        log = staged / "rollout.jsonl"
        opponents = []
        for index, source in enumerate(args.opponent_checkpoint):
            weights = source.read_bytes()
            path = staged / f"opponent-{index}.pt"
            path.write_bytes(weights)
            opponents.append((path, hashlib.sha256(weights).hexdigest()))
        for round_number in range(args.rounds):
            seed = (args.seed + round_number) % (1 << 64)
            print(f"BBK outcome round {round_number + 1}/{args.rounds}, rollout seed {seed}", file=sys.stderr)
            save_checkpoint(policy, behavior_checkpoint, VARIANT)
            opponent, opponent_sha = opponents[round_number % len(opponents)] if opponents else (None, None)
            collect_rollouts(args.trainer, seed, args.pairs, behavior_checkpoint, log, args.mode_suite,
                             opponent=opponent, squads=args.squads, centralized=centralized)
            rollouts = load_rollouts(log, args.pairs, args.mode_suite, opponent=opponent is not None,
                                     squads=args.squads, centralized=centralized,
                                     budget=args.decisions_per_round, seed=seed)
            replay_error = verify_behavior(policy, rollouts, batches(rollouts.sequences, rng), value_head)
            epochs = [
                train_epoch(policy, rollouts, batches(rollouts.sequences, rng), optimizer, value_head,
                            fixed_budget=args.decisions_per_round)
                for _ in range(args.epochs_per_round)
            ]
            rounds.append({
                "round": round_number + 1,
                "seed": seed,
                "games": 2 * args.pairs,
                "rollout_records": rollouts.labels.numel() - 1,
                "available_training_decisions": rollouts.available_decisions,
                "training_decisions": (rollouts.labels >= 0).sum().item(),
                "opponent_checkpoint_sha256": opponent_sha,
                "max_behavior_logp_error": replay_error,
                "outcomes": rollouts.outcomes,
                "epochs": epochs,
            })
            del rollouts

    delta = nn.utils.parameters_to_vector(policy.parameters()).detach() - initial
    save_checkpoint(policy, args.output, VARIANT)
    value_delta = None
    if value_head is not None:
        value_delta = (nn.utils.parameters_to_vector(value_head.parameters()).detach() - initial_value).norm().item()
    print(json.dumps({
        "variant": VARIANT,
        "seed": args.seed,
        "mode_suite": args.mode_suite,
        "starting_checkpoint_sha256": starting_sha,
        "actor_checkpoint_sha256": hashlib.sha256(args.output.read_bytes()).hexdigest(),
        "critic": args.critic,
        "squads": args.squads,
        "critic_parameter_delta_l2": value_delta,
        "decisions_per_round": args.decisions_per_round,
        "rollout_pairs": args.pairs,
        "rollout_temperature": ROLLOUT_TEMPERATURE,
        "epochs_per_round": args.epochs_per_round,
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
    parser.add_argument("--epochs-per-round", type=int, default=EPOCHS, choices=range(1, 17), metavar="[1..16]")
    parser.add_argument("--seed", type=int, default=17319)
    parser.add_argument("--mode-suite", choices=MODE_SUITES, default="classic-control")
    parser.add_argument("--critic", choices=("mean-return", "local", "centralized"), default="mean-return")
    parser.add_argument("--squads", action="store_true", help="balance 2v2 and 3v3 starts")
    parser.add_argument("--opponent-checkpoint", type=Path, action="append", default=[],
                        help="repeat to schedule frozen self-play opponents in round order")
    parser.add_argument("--decisions-per-round", type=int,
                        help="match informative decisions across mode, seat and squad size")
    args = parser.parse_args()
    modes = len(MODE_SUITES[args.mode_suite])
    if args.critic == "centralized" and not args.squads:
        parser.error("the centralized critic requires --squads")
    if args.squads and args.pairs % (2 * modes):
        parser.error("--squads needs a paired-start count divisible by twice the number of modes")
    if args.decisions_per_round is not None:
        strata = (4 if args.squads else 2) * modes
        if args.pairs < strata // 2 or args.decisions_per_round < strata or args.decisions_per_round % strata:
            parser.error("a decision budget needs at least one start and an equal positive quota per stratum")
    if args.output.resolve() in {path.resolve() for path in args.opponent_checkpoint}:
        parser.error("training output would overwrite a frozen opponent checkpoint")

    configure_torch()
    run(args)


if __name__ == "__main__":
    main()
