#!/usr/bin/env python3
"""Offline same-turn movement lookahead with the exact packaged hybrid MoE.

Uses scale-invariant dispersion normalization for the root prior, continuation
value scoring (productive mass + calibrated continuation advantage), and exact
branch-and-bound pruning so branches that cannot mathematically overturn the
greedy move under the bounded bonus are skipped.
"""

import argparse
import json
import math
import sys
from pathlib import Path

import cloud_telemetry

BONUS = 0.35
MAX_BRANCHES = 4
SCORING_MODES = ("legacy-exhaustive", "new-exhaustive", "new-pruned")


def rerank(root_log_probabilities, productive_masses, greedy):
    """Bounded confidence heuristic; neither softmax nor this utility is a win probability."""
    if greedy not in productive_masses:
        return greedy
    if any(not math.isfinite(mass) or not 0.0 <= mass <= 1.0
           for mass in productive_masses.values()):
        raise ValueError("invalid projected probability mass")
    return max(sorted(productive_masses),
               key=lambda i: (root_log_probabilities[i] + BONUS * productive_masses[i], i == greedy))


def normalized_root_log_probabilities(legal_logits, branch_indices):
    """Scale-invariant root log-probabilities normalized by competing-branch dispersion."""
    if len(branch_indices) >= 2:
        branch_values = legal_logits[branch_indices]
        span = max(1.0, float((branch_values.max() - branch_values.min()).item()))
    else:
        span = 1.0
    return (legal_logits / span).log_softmax(dim=0).tolist()


def contenders(root_log_probabilities, branch_indices, greedy, bonus=BONUS):
    """Return branch indices that could mathematically overturn greedy under bounded bonus.

    Because continuation values lie in [0, 1], any alternative i whose root
    log-probability plus `bonus` does not exceed greedy cannot beat greedy even
    when its continuation value is 1.0 and greedy's is 0.0. If no competing
    branch survives, return an empty list so zero branch evaluations are needed.
    Use the same addition as the reranker to preserve its floating-point tie rule.
    """
    if greedy not in branch_indices:
        return []
    greedy_lp = root_log_probabilities[greedy]
    challengers = [
        i for i in branch_indices
        if i != greedy and root_log_probabilities[i] + bonus > greedy_lp
    ]
    if not challengers:
        return []
    return [greedy, *challengers]


def continuation_value(future_logits, future_actions, productive):
    """Bounded [0, 1] continuation score combining calibrated productive mass and advantage."""
    if not productive:
        return 0.0
    span = (
        max(1.0, float((future_logits.max() - future_logits.min()).item()))
        if future_logits.numel() >= 2
        else 1.0
    )
    probability = (future_logits / span).softmax(dim=0)
    mass = min(1.0, float(probability[productive].sum().item()))
    end_indices = [
        idx for idx, action in enumerate(future_actions) if action.get("kind") == "end_turn"
    ]
    baseline = (
        float(future_logits[end_indices[0]].item())
        if end_indices
        else float(future_logits.mean().item())
    )
    advantage = (float(future_logits[productive].max().item()) - baseline) / span
    advantage_score = 1.0 / (1.0 + math.exp(-max(-10.0, min(10.0, 2.0 * advantage))))
    return min(1.0, max(0.0, 0.5 * mass + 0.5 * advantage_score))


def evaluated_indices(root_lp, branch_indices, greedy, scoring):
    if scoring not in SCORING_MODES:
        raise ValueError("invalid predictive scoring mode")
    if greedy not in branch_indices:
        return []
    if scoring == "new-pruned":
        return contenders(root_lp, branch_indices, greedy)
    return list(branch_indices)


def serve(checkpoint, variant, scoring="new-pruned"):
    # Use the artifact's production model, architecture, and feature implementation;
    # do not fall back to a nearby trainer copy or initialize any weights.
    directory = checkpoint.resolve().parent
    sys.path.insert(0, str(directory))
    import runner
    import torch

    if Path(runner.__file__).resolve() != directory / "runner.py":
        raise ValueError("predictive worker must use the packaged runner")
    runner.configure_torch()
    policy = runner.load_checkpoint(checkpoint, variant)
    if variant != runner.COMBINED_VARIANT or policy.head != "hybrid":
        raise ValueError("predictive worker requires the packaged hybrid Fleetworks MoE")
    policy.eval()
    current_game, memory = None, {}

    def evaluate(row, state):
        if "teacher" in row or "critic_state" in row:
            raise ValueError("training-only information supplied to actor")
        frame = runner.Frame(*(field.unsqueeze(0) for field in runner.build_frame(row)))
        logits, next_state = policy(frame, 1, state)
        legal_logits = logits[0, :len(row["actions"])]
        if not torch.isfinite(legal_logits).all().item():
            raise ValueError("nonfinite MoE logits")
        return legal_logits, next_state

    with torch.inference_mode():
        for row in runner.decision_rows(sys.stdin):
            game, unit = runner.unit_key(row)
            if game != current_game:
                current_game = game
                memory.clear()
            branches = row.pop("lookahead")
            indices = [branch["root_index"] for branch in branches]
            if (len(branches) > MAX_BRANCHES or len(indices) != len(set(indices))
                    or any(not 0 <= i < len(row["actions"]) for i in indices)):
                raise ValueError("invalid projected movement budget")
            if row.get("forced") and branches:
                raise ValueError("forced choice cannot have projected branches")
            logits, state = evaluate(row, memory.get(unit))
            greedy = logits.argmax().item()
            selected = greedy
            evaluated_ids = []
            evaluated_candidates = 0
            if greedy in indices:
                root_lp = (logits.log_softmax(dim=0).tolist() if scoring == "legacy-exhaustive"
                           else normalized_root_log_probabilities(logits, indices))
                active = set(evaluated_indices(root_lp, indices, greedy, scoring))
                if active:
                    masses = {}
                    for branch in branches:
                        if branch["root_index"] not in active:
                            continue
                        future = branch["request"]
                        if runner.unit_key(future) != (game, unit):
                            raise ValueError("a movement hypothesis changed the acting unit")
                        productive = branch["productive"]
                        if (len(productive) != len(set(productive))
                                or any(not 0 <= i < len(future["actions"]) for i in productive)):
                            raise ValueError("invalid future action indices")
                        future_logits, _ = evaluate(future, state)
                        if scoring == "legacy-exhaustive":
                            probability = future_logits.softmax(dim=0)
                            value = min(1.0, probability[productive].sum().item()) if productive else 0.0
                        else:
                            value = continuation_value(future_logits, future["actions"], productive)
                        masses[branch["root_index"]] = value
                        evaluated_ids.append(branch["root_index"])
                        evaluated_candidates += len(future["actions"])
                    selected = rerank(root_lp, masses, greedy)
            # The hypothetical recurrent states never enter the actual history.
            if state is not None:
                memory[unit] = state
            # Publish only the root. Search scores cover a pruned subset and
            # use a different scale, so there is no comparable second vector.
            if len(row["actions"]) > 1 and not row.get("forced") and cloud_telemetry.enabled():
                cloud_telemetry.board(row, logits.tolist(), selected, greedy=greedy,
                                      basis="Search" if evaluated_ids else "Neural")
            print(json.dumps({
                "selected": selected,
                "greedy": greedy,
                "evaluated_branches": len(evaluated_ids),
                "evaluated_branch_ids": evaluated_ids,
                "evaluated_branch_candidates": evaluated_candidates,
            }), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("serve",))
    parser.add_argument("--checkpoint", required=True, type=Path)
    parser.add_argument("--variant", required=True)
    parser.add_argument("--scoring", choices=SCORING_MODES, default="new-pruned")
    args = parser.parse_args()
    serve(args.checkpoint, args.variant, args.scoring)


if __name__ == "__main__":
    main()
