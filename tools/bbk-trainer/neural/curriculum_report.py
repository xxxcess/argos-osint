#!/usr/bin/env python3
"""Verify the shared held-out BBK schedule and summarize training and match results."""

import argparse
import json
from collections import Counter
from pathlib import Path
from statistics import mean


SUITES = ("classic-control", "classic-discovery", "all")
CHECKPOINTS = ("imitated", "outcome-tuned")
MODES = ("classic", "control", "discovery")
OUTCOMES = ("gnn_win", "planner_win", "draw", "truncated")


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8"))


def match_schedule(report):
    if report["held_out_pairs"] != 144 or report["seed"] != 79013:
        raise ValueError("unexpected BBK evaluation seed or paired-start count")
    schedule = tuple(
        (row["pair"], row["mode"], row["starting_hour"], row["gnn_seat"])
        for row in report["matches"]
    )
    counts = Counter((mode, hour, seat) for _, mode, hour, seat in schedule)
    expected = {(mode, hour, seat): 4 for mode in MODES for hour in range(0, 24, 2) for seat in ("P1", "P2")}
    if counts != expected or len(set(schedule)) != 288:
        raise ValueError("evaluation must cover every mode, clock phase and seat evenly")
    return schedule


def match_cells(rows, mode):
    selected = [row for row in rows if row["mode"] == mode]
    counts = Counter(row["result"] for row in selected)
    if counts.keys() - set(OUTCOMES):
        raise ValueError("unrecognized game outcome")
    return "/".join(str(counts[name]) for name in OUTCOMES)


def discovery_margin(rows):
    margins = []
    for row in rows:
        if row["mode"] == "discovery":
            seat = ("P1", "P2").index(row["gnn_seat"])
            scores = row["objective_scores"]
            margins.append(scores[seat] - scores[1 - seat])
    return mean(margins)


def render(directory, source):
    print(f"## BBK training mode comparison\n\nSource `{source}`. Outcomes are wins/losses/draws/truncations against the planner.")
    print("Each checkpoint used the same 144 paired starts, with 96 games per mode.\n")
    print("| Training modes | Checkpoint | Classic | Control | Discovery | Mean Discovery tile margin | p95 decision (µs) |")
    print("| --- | --- | ---: | ---: | ---: | ---: | ---: |")
    reference = None
    for suite in SUITES:
        arm = directory / f"bbk-mode-{suite}"
        if (arm / "source.txt").read_text(encoding="utf-8").strip() != source:
            raise ValueError(f"{suite} was produced from a different source revision")
        for checkpoint in CHECKPOINTS:
            report = read_json(arm / f"{checkpoint}-matches.json")
            schedule = match_schedule(report)
            if reference is not None and reference != schedule:
                raise ValueError("checkpoint match schedules differ")
            reference = schedule
            rows = report["matches"]
            cells = " | ".join(match_cells(rows, mode) for mode in MODES)
            latency = report["inference"]["p95_round_trip_us"]
            print(f"| {suite} | {checkpoint} | {cells} | {discovery_margin(rows):+.2f} | {latency} |")

    print("\nAll arms used 96 imitation games, 8 imitation epochs and four outcome rounds of 48 starts per round.\n")
    print("| Training modes | Imitation decisions | Outcome decisions | Outcome optimizer steps | Imitation + outcome time (s) |")
    print("| --- | ---: | ---: | ---: | ---: |")
    for suite in SUITES:
        arm = directory / f"bbk-mode-{suite}"
        imitation = read_json(arm / "imitation.json")
        outcome = read_json(arm / "outcome-training.json")
        if (imitation["training_games"], imitation["seed"], imitation["epochs"]) != (96, 42, 8):
            raise ValueError(f"{suite} used an unexpected imitation budget")
        if (outcome["mode_suite"], outcome["rollout_pairs"], outcome["seed"], len(outcome["rounds"])) != (suite, 48, 17319, 4):
            raise ValueError(f"{suite} used an unexpected outcome budget")
        decisions = sum(round_["training_decisions"] for round_ in outcome["rounds"])
        duration = imitation["training_seconds"] + outcome["training_seconds"]
        print(f"| {suite} | {imitation['training_decisions']} | {decisions} | {outcome['optimizer_steps']} | {duration:.1f} |")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("artifacts", type=Path)
    parser.add_argument("source")
    args = parser.parse_args()
    render(args.artifacts, args.source)
