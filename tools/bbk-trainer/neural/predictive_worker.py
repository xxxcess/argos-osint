#!/usr/bin/env python3
"""Offline same-turn movement lookahead with the exact packaged hybrid MoE."""

import argparse
import json
import math
import sys
from pathlib import Path

BONUS = 0.35
MAX_BRANCHES = 4


def rerank(root_log_probabilities, productive_masses, greedy):
    """Bounded confidence heuristic; neither softmax nor this utility is a win probability."""
    if greedy not in productive_masses:
        return greedy
    if any(not math.isfinite(mass) or not 0.0 <= mass <= 1.0
           for mass in productive_masses.values()):
        raise ValueError("invalid projected probability mass")
    return max(sorted(productive_masses),
               key=lambda i: (root_log_probabilities[i] + BONUS * productive_masses[i], i == greedy))


def serve(checkpoint, variant):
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
            evaluated = 0
            if greedy in indices:
                masses = {}
                for branch in branches:
                    future = branch["request"]
                    if runner.unit_key(future) != (game, unit):
                        raise ValueError("a movement hypothesis changed the acting unit")
                    productive = branch["productive"]
                    if (len(productive) != len(set(productive))
                            or any(not 0 <= i < len(future["actions"]) for i in productive)):
                        raise ValueError("invalid future action indices")
                    future_logits, _ = evaluate(future, state)
                    probability = future_logits.softmax(dim=0)
                    # Normalized mass of positive-score production shortlist actions.
                    # Bounded for float32 rounding; comparison is an exploratory heuristic.
                    mass = probability[productive].sum().item() if productive else 0.0
                    masses[branch["root_index"]] = min(1.0, mass)
                    evaluated += 1
                selected = rerank(logits.log_softmax(dim=0).tolist(), masses, greedy)
            # The hypothetical recurrent states never enter the actual history.
            if state is not None:
                memory[unit] = state
            print(json.dumps({"selected": selected, "greedy": greedy,
                              "evaluated_branches": evaluated}), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("serve",))
    parser.add_argument("--checkpoint", required=True, type=Path)
    parser.add_argument("--variant", required=True)
    args = parser.parse_args()
    serve(args.checkpoint, args.variant)


if __name__ == "__main__":
    main()
