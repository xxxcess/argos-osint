"""Check paired BBK match reports and publish the comparison."""

import argparse
from collections import Counter, defaultdict
import json
from pathlib import Path


VARIANTS = ("cnn-gnn", "cnn-gnn-gru", "cnn-gnn-tcn")
MODES = ("classic", "control")
OUTCOMES = {
    "gnn_win": "gnn_wins",
    "planner_win": "planner_wins",
    "draw": "draws",
    "truncated": "truncated",
}


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8"))


def verify_matches(report, variant, pairs=48, seed=42):
    if report["variant"] != variant or report["ruleset"] != 4:
        raise ValueError(f"{variant}: wrong policy or ruleset")
    if report["seed"] != seed or report["held_out_pairs"] != pairs:
        raise ValueError(f"{variant}: wrong held-out schedule")
    by_pair = defaultdict(list)
    for match in report["matches"]:
        by_pair[match["pair"]].append(match)
    if set(by_pair) != set(range(pairs)):
        raise ValueError(f"{variant}: incomplete matched starts")

    totals = {mode: Counter(dict.fromkeys(OUTCOMES.values(), 0)) for mode in MODES}
    for pair, games in by_pair.items():
        mode = MODES[pair % len(MODES)]
        hour = (pair // len(MODES) % 12) * 2
        if sorted(game["gnn_seat"] for game in games) != ["P1", "P2"]:
            raise ValueError(f"{variant}: missing seat swap for pair {pair}")
        for game in games:
            if game["mode"] != mode or game["starting_hour"] != hour:
                raise ValueError(f"{variant}: incorrect start for pair {pair}")
            totals[mode][OUTCOMES[game["result"]]] += 1

    expected = [{"mode": mode, **totals[mode]} for mode in MODES]
    if report["by_mode"] != expected:
        raise ValueError(f"{variant}: per-mode totals disagree with match records")
    return expected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("source")
    parser.add_argument("--variant", choices=(*VARIANTS, "cnn-gnn-gru-tcn"))
    args = parser.parse_args()
    variants = (args.variant,) if args.variant else VARIANTS
    comparison = {"source": args.source, "variants": {}}
    training_counts = None
    print("## BBK neural policies vs. planner\n")
    print("| Variant | Mode | Neural wins | Planner wins | Draws | Turn limit |")
    print("| --- | --- | ---: | ---: | ---: | ---: |")
    for variant in variants:
        report = read_json(args.output / f"{variant}-matches.json")
        by_mode = verify_matches(report, variant)
        training = read_json(args.output / f"{variant}-training.json")
        if (training["variant"], training["training_games"], training["seed"], training["epochs"]) != (
            variant, 96, 42, 8
        ):
            raise ValueError(f"{variant}: wrong training configuration")
        counts = (training["training_records"], training["training_decisions"])
        if not 0 < counts[1] <= counts[0] or (training_counts is not None and counts != training_counts):
            raise ValueError(f"{variant}: training record counts disagree")
        training_counts = counts
        comparison["variants"][variant] = {
            "by_mode": by_mode,
            "training": training,
            "inference": report["inference"],
        }
        for row in by_mode:
            print(
                "| {} | {mode} | {gnn_wins} | {planner_wins} | {draws} | {truncated} |".format(
                    variant, **row
                )
            )
    (args.output / "comparison.json").write_text(
        json.dumps(comparison, indent=2) + "\n", encoding="utf-8"
    )


if __name__ == "__main__":
    main()
