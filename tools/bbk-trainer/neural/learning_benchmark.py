#!/usr/bin/env python3
"""Run paired BBK memory and actor-critic experiments from frozen CI checkpoints."""

import argparse
import hashlib
import json
import subprocess
import sys
from collections import Counter
from pathlib import Path

from curriculum_report import match_schedule


NEURAL = Path(__file__).resolve().parent
MODES = ("classic", "control", "discovery")
VARIANT = "cnn-gnn-gru-tcn"
MATCH_SEED = 79013
ROUNDS = 2
STAGES = (
    ("mean-return", "mean-return", "imitation", ()),
    ("local-value", "local", "imitation", ()),
    ("local-continued", "local", "local-value", ()),
    ("self-play", "local", "local-value", ("imitation", "local-value")),
    ("centralized", "centralized", "local-value", ("imitation", "local-value")),
    ("planner-rematch", "local", "self-play", ()),
    ("league-rematch", "local", "self-play", ("self-play", "centralized")),
)
ROLLOUT_SEEDS = {"imitation": 17319, "local-value": 17321, "self-play": 17323}


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def run_report(command, path):
    with path.open("w", encoding="utf-8") as output:
        subprocess.run(command, stdout=output, check=True)
    return json.loads(path.read_text(encoding="utf-8"))


def play(args, name, checkpoint, *, opponent=None, squads=True, reset=False):
    pairs = args.held_out_pairs if squads else 144
    command = [str(args.trainer), "benchmark-neural", "--pairs", str(pairs), "--seed", str(MATCH_SEED),
               "--mode-suite", "all", "--variant", VARIANT, "--python", sys.executable,
               "--worker", str(NEURAL / "runner.py"), "--checkpoint", str(checkpoint)]
    if squads:
        command.append("--squads")
    if opponent is not None:
        command.extend(("--opponent-checkpoint", str(opponent)))
    if reset:
        command.append("--reset-gru")
    report = run_report(command, args.output / f"{name}-matches.json")
    if report["seed"] != MATCH_SEED or report["held_out_pairs"] != pairs or len(report["matches"]) != 2 * pairs:
        raise ValueError(f"{name} has an unexpected held-out schedule")
    return report


def paired_schedule(report):
    schedule = []
    for left, right in zip(report["matches"][::2], report["matches"][1::2]):
        keys = ("pair", "start_sha256", "mode", "starting_hour", "squad_size")
        start = tuple(left.get(key) for key in keys)
        if start != tuple(right.get(key) for key in keys) or [left["gnn_seat"], right["gnn_seat"]] != ["P1", "P2"]:
            raise ValueError("paired games must share a start and swap seats")
        schedule.append(start)
    if len({start[0] for start in schedule}) != len(schedule):
        raise ValueError("a paired start was repeated")
    return schedule


def train(args, name, critic, checkpoints, start, opponents):
    seed = ROLLOUT_SEEDS[start]
    command = [
        sys.executable, str(NEURAL / "outcome_train.py"), "--trainer", str(args.trainer),
        "--checkpoint", str(checkpoints[start]), "--output", str(checkpoints[name]),
        "--mode-suite", "all", "--squads", "--critic", critic,
        "--rounds", str(ROUNDS), "--epochs-per-round", str(args.epochs_per_round),
        "--pairs", str(args.rollout_pairs), "--decisions-per-round", str(args.decisions_per_round),
        "--seed", str(seed),
    ]
    for opponent in opponents:
        command.extend(("--opponent-checkpoint", str(checkpoints[opponent])))
    report = run_report(command, args.output / f"{name}-training.json")
    budget = [entry["training_decisions"] for entry in report["rounds"]]
    expected = [digest(checkpoints[opponent]) for opponent in opponents] if opponents else [None] * ROUNDS
    if (budget != [args.decisions_per_round] * ROUNDS
            or [entry["seed"] for entry in report["rounds"]] != list(range(seed, seed + ROUNDS))
            or report["optimizer_steps"] != ROUNDS * args.epochs_per_round
            or report["starting_checkpoint_sha256"] != digest(checkpoints[start])
            or report["actor_checkpoint_sha256"] != digest(checkpoints[name])
            or [entry["opponent_checkpoint_sha256"] for entry in report["rounds"]] != expected):
        raise ValueError(f"{name} trained with an unexpected budget or checkpoint")
    if report["parameter_delta_l2"] <= 0 or (critic != "mean-return" and report["critic_parameter_delta_l2"] <= 0):
        raise ValueError(f"{name} did not update the expected training parameters")


def win_cells(records, opponent="planner_win"):
    counts = Counter(row["result"] for row in records)
    return "/".join(str(counts[key]) for key in ("gnn_win", opponent, "draw", "truncated"))


def summary(args, matches, probe, duel, rematch):
    print("## BBK learning pilot\n")
    print(f"Curriculum source `{args.source}`. One training seed schedule. "
          f"Each tuning stage scored {ROUNDS * args.decisions_per_round:,} decisions "
          f"over {ROUNDS * args.epochs_per_round} optimizer updates.\n")
    print("Held-out games against the planner. Cells are wins/losses/draws/truncations. "
          "The memory rows use identical checkpoints and starts.\n")
    print("| Policy | Classic | Control | Discovery | 2v2 | 3v3 | Decisions | CPU p95 (ms) |")
    print("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
    for name, report in matches.items():
        games = report["matches"]
        groups = [win_cells(row for row in games if row["mode"] == mode) for mode in MODES]
        groups.extend(win_cells(row for row in games if row["squad_size"] == size) for size in (2, 3))
        inference = report["inference"]
        print(f"| {name} | {' | '.join(groups)} | {inference['decisions']:,} "
              f"| {inference['p95_round_trip_us'] / 1000:.3f} |")
    print("\n### Second generation against its matched control\n")
    print("Both actors start from the same first-generation self-play checkpoint. "
          "Only the training opponents differ. League wins, planner-trained wins, "
          f"draws and truncations on paired starts: {win_cells(rematch['matches'], 'opponent_win')}.\n")
    print("### Receipt follow-up probe\n")
    print("One scored follow-up after a scripted action on held-out synthetic datasets. "
          "Both policies use the same frozen graph and temporal weights.\n")
    print("| GRU | Receipt lag | Correct / decisions | New verified / decision | Repeats | Blocked | Unsupported executions |")
    print("| --- | ---: | ---: | ---: | ---: | ---: | ---: |")
    for policy, lags in probe["policies_by_receipt_lag"].items():
        for lag, row in lags.items():
            print(f"| {policy} | {lag} | {row['correct']}/{row['followup_decisions']} "
                  f"| {row['verified_findings_per_followup']:.3f} | {row['duplicates']} "
                  f"| {row['blocked_proposals']} | {row['unsupported_executions']} |")
    if duel is not None:
        print("\n### Classic + Discovery versus Classic + Control\n")
        print("Discovery-trained results against Control-trained on the planner's seat-swapped starts. "
              "These curriculum checkpoints used equal game counts and different decision counts.\n")
        print("| Test mode | Discovery wins / Control wins / draws / truncations |")
        print("| --- | ---: |")
        for mode in MODES:
            games = (row for row in duel["matches"] if row["mode"] == mode)
            print(f"| {mode} | {win_cells(games, 'opponent_win')} |")
        print("\n| Training mix | Imitation decisions | Outcome decisions | CPU p95 (ms) |")
        print("| --- | ---: | ---: | ---: |")
        for mode, timing in (("discovery", duel["inference"]), ("control", duel["opponent_inference"])):
            arm = args.arms / f"bbk-mode-classic-{mode}"
            imitation = json.loads((arm / "imitation.json").read_text(encoding="utf-8"))
            outcome = json.loads((arm / "outcome-training.json").read_text(encoding="utf-8"))
            decisions = sum(entry["training_decisions"] for entry in outcome["rounds"])
            print(f"| Classic + {mode.title()} | {imitation['training_decisions']:,} "
                  f"| {decisions:,} | {timing['p95_round_trip_us'] / 1000:.3f} |")
    print("\nThe held-out outcomes and CPU round trips describe this pilot. "
          "The receipt probe covers a single follow-up.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--trainer", required=True, type=Path)
    parser.add_argument("--arms", required=True, type=Path, help="downloaded curriculum artifacts")
    parser.add_argument("--source", required=True, help="expected curriculum artifact revision")
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--rollout-pairs", type=int, default=24)
    parser.add_argument("--held-out-pairs", type=int, default=36)
    parser.add_argument("--decisions-per-round", type=int, default=384)
    parser.add_argument("--epochs-per-round", type=int, default=4)
    parser.add_argument("--skip-curriculum-duel", action="store_true", help="run just the learning smoke")
    args = parser.parse_args()
    if args.held_out_pairs < 6 or args.held_out_pairs % 6:
        parser.error("held-out squad pair count must be a positive multiple of six")
    args.output.mkdir(parents=True, exist_ok=True)
    control, discovery = (args.arms / f"bbk-mode-classic-{mode}" for mode in ("control", "discovery"))
    for arm in (control, discovery):
        if (arm / "source.txt").read_text(encoding="utf-8").strip() != args.source:
            raise ValueError(f"{arm.name} was built from a different source")

    checkpoints = {"imitation": discovery / "imitated.pt"}
    for name, critic, start, opponents in STAGES:
        checkpoints[name] = args.output / f"{name}.pt"
        train(args, name, critic, checkpoints, start, opponents)

    matches = {name: play(args, name, path) for name, path in checkpoints.items()}
    memory_checkpoint = discovery / "outcome-tuned.pt"
    matches["gru-carry"] = play(args, "gru-carry", memory_checkpoint)
    matches["gru-reset"] = play(args, "gru-reset", memory_checkpoint, reset=True)
    reference = paired_schedule(matches["imitation"])
    for name, report in matches.items():
        if paired_schedule(report) != reference:
            raise ValueError(f"{name} evaluated different held-out starts")
    rematch = play(args, "league-duel", checkpoints["league-rematch"], opponent=checkpoints["planner-rematch"])
    if paired_schedule(rematch) != reference:
        raise ValueError("league duel used different held-out starts")

    probe_path = args.output / "receipt-memory.json"
    subprocess.run(
        [sys.executable, str(NEURAL / "dataset_memory_probe.py"), "--output", str(probe_path),
         "--fixtures", str(control / "dataset-fixtures.jsonl"), "--checkpoint", str(memory_checkpoint)],
        check=True,
    )
    probe = json.loads(probe_path.read_text(encoding="utf-8"))
    duel = None
    if not args.skip_curriculum_duel:
        duel = play(args, "curriculum-duel", memory_checkpoint, opponent=control / "outcome-tuned.pt", squads=False)
        for arm in (control, discovery):
            planner = json.loads((arm / "outcome-tuned-matches.json").read_text(encoding="utf-8"))
            if match_schedule(duel) != match_schedule(planner) or paired_schedule(duel) != paired_schedule(planner):
                raise ValueError("the direct matchup and planner benchmarks used different starts")
    (args.output / "source.txt").write_text(args.source + "\n", encoding="utf-8")
    (args.output / "checkpoints.json").write_text(json.dumps({
        **{name: digest(path) for name, path in checkpoints.items()},
        "classic-discovery-outcome": digest(memory_checkpoint),
        "classic-control-outcome": digest(control / "outcome-tuned.pt"),
    }, indent=2) + "\n", encoding="utf-8")
    summary(args, matches, probe, duel, rematch)

    # The architecture summary also imports this script on a runner without PyTorch.
    from league_transfer import compare

    compare(control / "dataset-fixtures.jsonl", checkpoints, args.output)


if __name__ == "__main__":
    main()
