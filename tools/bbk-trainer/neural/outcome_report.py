"""Verify held-out outcomes before and after BBK outcome training."""

import argparse
import json
from pathlib import Path

from benchmark_report import read_json, verify_matches


VARIANT = "cnn-gnn-gru-tcn"
EVALUATION_SEED = 79013
EVALUATION_PAIRS = 96
TRAINING_SEED = 17319
TRAINING_PAIRS = 48
TRAINING_ROUNDS = 4


def verify_training(training):
    if training["variant"] != VARIANT or training["seed"] != TRAINING_SEED:
        raise ValueError("unexpected outcome training policy or seed")
    if training["rollout_pairs"] != TRAINING_PAIRS:
        raise ValueError("unexpected rollout schedule")
    rounds = training["rounds"]
    if len(rounds) != TRAINING_ROUNDS:
        raise ValueError("incomplete outcome training")
    for index, round_ in enumerate(rounds):
        if round_["seed"] != TRAINING_SEED + index or round_["games"] != 2 * TRAINING_PAIRS:
            raise ValueError("unexpected outcome training round")
    if training["optimizer_steps"] <= 0 or not training["parameter_delta_l2"] > 0:
        raise ValueError("outcome training did not update the policy")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("source")
    args = parser.parse_args()
    training = read_json(args.output / "outcome-training.json")
    verify_training(training)
    combined = {"source": args.source, "training": training, "checkpoints": {}}
    print("## Combined BBK policy vs. planner\n")
    print("| Checkpoint | Mode | Neural wins | Planner wins | Draws | Turn limit |")
    print("| --- | --- | ---: | ---: | ---: | ---: |")
    for checkpoint in ("imitated", "outcome-tuned"):
        report = read_json(args.output / f"{checkpoint}-matches.json")
        by_mode = verify_matches(report, VARIANT, EVALUATION_PAIRS, EVALUATION_SEED)
        combined["checkpoints"][checkpoint] = {"by_mode": by_mode, "inference": report["inference"]}
        for row in by_mode:
            print(
                "| {} | {mode} | {gnn_wins} | {planner_wins} | {draws} | {truncated} |".format(
                    checkpoint, **row
                )
            )
    (args.output / "comparison.json").write_text(
        json.dumps(combined, indent=2) + "\n", encoding="utf-8"
    )


if __name__ == "__main__":
    main()
