#!/usr/bin/env python3
"""Audit the mirrored Classic matches in a BBK benchmark-neural report."""

import argparse
from collections import Counter, defaultdict
import hashlib
import json
from pathlib import Path
import re

from benchmark_report import OUTCOMES
from learning_benchmark import MATCH_SEED, MODES, paired_schedule


CLASSIC_PAIRS = 100
SHA256 = re.compile(r"[0-9a-f]{64}")


def integer(value, minimum=0):
    return type(value) is int and value >= minimum


def decision_timing(rows):
    """Summarize completed decisions only. Older reports contain p95 alone."""
    fields = {"decision_budget_us", "over_budget", "p50_decision_us"}
    if not any(fields.intersection(row) for row in rows):
        return None
    result = {}
    for row in rows:
        mode = row["mode"]
        if (not integer(row.get("decision_budget_us")) or row["decision_budget_us"] != 750_000
                or any(not isinstance(row.get(key), list) or len(row[key]) != 2
                       or not all(integer(x) for x in row[key])
                       for key in ("p50_decision_us", "p95_decision_us", "over_budget"))):
            raise ValueError(f"{mode} incomplete or invalid decision timing")
        result[mode] = {}
        for slot, policy in enumerate(("candidate", "planner")):
            count = row["decisions"][slot]
            late = row["over_budget"][slot]
            median = row["p50_decision_us"][slot]
            p95 = row["p95_decision_us"][slot]
            on_time = count - late
            if (late > count or median > p95 or any(
                    (value <= row["decision_budget_us"]) != (on_time * 100 >= count * percentile)
                    for value, percentile in ((median, 50), (p95, 95)))):
                raise ValueError(f"{mode} inconsistent {policy} decision timing")
            result[mode][policy] = dict(
                decisions=count, p50_us=median, p95_us=p95, budget_us=row["decision_budget_us"],
                over_budget=late, within_budget=on_time, at_least_99_percent=on_time * 100 >= count * 99,
            )
    return result


def audit_classic_replay(report):
    """Reconcile per-seat engine replay and observation perturbation counts."""
    matches = report["matches"]
    if "classic_replay" not in report:
        if any("replay" in game for game in matches):
            raise ValueError("Classic replay records lack totals")
        return None
    declared = report["classic_replay"]
    totals = dict(matches_checked=0, commands_replayed=0, events_compared=0,
                  visibility_decisions=0, hidden_mutations=0,
                  replay_divergences=0, visibility_divergences=0)
    for game in matches:
        if game["mode"] != "classic":
            if "replay" in game:
                raise ValueError("Classic replay attached to a different mode")
            continue
        row = game.get("replay")
        if not isinstance(row, dict):
            raise ValueError("missing Classic replay for a seat")
        digest = row.get("final_state_sha256")
        if not isinstance(digest, str) or not SHA256.fullmatch(digest):
            raise ValueError("invalid Classic replay state digest")
        for key in ("commands_replayed", "visibility_decisions"):
            if not integer(row.get(key)) or row[key] != game["decisions"]:
                raise ValueError(f"Classic replay {key} must cover every decision")
        if not integer(row.get("events_compared"), 1) or not integer(row.get("hidden_mutations"), 1):
            raise ValueError("Classic replay lacks events or hidden-state perturbations")
        totals["matches_checked"] += 1
        for key in ("commands_replayed", "events_compared", "visibility_decisions", "hidden_mutations"):
            totals[key] += row[key]
    if not isinstance(declared, dict) or any(
        not integer(declared.get(key)) or declared[key] != value for key, value in totals.items()
    ):
        raise ValueError("Classic replay totals disagree or contain divergences")
    return totals


def audit_report(report, seed=MATCH_SEED):
    if (not integer(report["ruleset"]) or report["ruleset"] != 4
            or not integer(report["planner_version"], 1)
            or report.get("opponent_inference") is not None):
        raise ValueError("expected a V4 benchmark against the Planner")
    if not integer(report["seed"]) or report["seed"] != seed:
        raise ValueError(f"expected benchmark seed {seed}")
    pairs = report["held_out_pairs"]
    matches = report["matches"]
    if not integer(pairs, CLASSIC_PAIRS) or len(matches) != 2 * pairs:
        raise ValueError("held-out pair count disagrees with the match records or is below 100")
    if any(not integer(game["pair"]) for game in matches):
        raise ValueError("invalid pair number in match records")
    schedule = paired_schedule(report)
    if [start[0] for start in schedule] != list(range(pairs)):
        raise ValueError("expected a complete held-out schedule from pair zero")

    classic_starts = set()
    classic_pairs = 0
    for pair, digest, mode, hour, _ in schedule:
        if not isinstance(digest, str) or not SHA256.fullmatch(digest):
            raise ValueError(f"pair {pair} has no valid start SHA-256")
        if mode not in MODES or not integer(hour) or hour not in range(0, 24, 2):
            raise ValueError(f"pair {pair} has an invalid mode or clock phase")
        if mode == "classic":
            classic_pairs += 1
            classic_starts.add(digest)
    if classic_pairs != CLASSIC_PAIRS or len(classic_starts) != CLASSIC_PAIRS:
        raise ValueError(f"expected {CLASSIC_PAIRS} unique mirrored Classic starts")

    evaluation = report.get("evaluation", {})
    max_turns = evaluation.get("max_unit_turns")
    max_actions = evaluation.get("max_actions_per_unit_turn")
    if (evaluation.get("strict_choices") is not True
            or not integer(max_turns, 1) or not integer(max_actions, 1)):
        raise ValueError("missing strict, shared decision limits for the benchmark")

    totals = defaultdict(lambda: Counter(dict.fromkeys(OUTCOMES.values(), 0)))
    decisions_by_mode = Counter()
    for game in matches:
        result = game["result"]
        turns, decisions = game["completed_turns"], game["decisions"]
        if result not in OUTCOMES:
            raise ValueError(f"pair {game['pair']} has an invalid Planner matchup outcome")
        if not integer(turns) or turns > max_turns or not integer(decisions, max(1, turns)):
            raise ValueError(f"pair {game['pair']} has invalid turn or decision counts")
        # A turn can end in a forced End Turn, and a terminal move can leave a partial turn.
        if decisions > min(turns + 1, max_turns) * (max_actions + 1):
            raise ValueError(f"pair {game['pair']} exceeded the reported decision limit")
        if result == "truncated" and turns != max_turns:
            raise ValueError(f"pair {game['pair']} was truncated before the turn limit")
        totals[game["mode"]][OUTCOMES[result]] += 1
        decisions_by_mode[game["mode"]] += decisions

    declared_totals = report["by_mode"]
    if (len(declared_totals) != len(totals)
            or {row["mode"] for row in declared_totals} != totals.keys()):
        raise ValueError("reported outcome modes disagree with the match records")
    for row in declared_totals:
        mode = row["mode"]
        if row != {"mode": mode, **totals[mode]} or any(
            not integer(row[key]) for key in OUTCOMES.values()
        ):
            raise ValueError(f"{mode} outcome totals disagree with the match records")

    timing = evaluation["modes"]
    if len(timing) != len(totals) or {row["mode"] for row in timing} != totals.keys():
        raise ValueError("reported timing modes disagree with the match records")
    for row in timing:
        mode = row["mode"]
        counts = row["decisions"]
        if (len(counts) != 2 or not all(integer(value, 1) for value in counts)
                or sum(counts) != decisions_by_mode[mode]):
            raise ValueError(f"{mode} timed decisions disagree with the match records")

    classic = totals["classic"]
    replay = audit_classic_replay(report)
    return {
        "gate": "BBK-2",
        "status": "pending",
        "seed": seed,
        "ruleset": report["ruleset"],
        "variant": report["variant"],
        "planner_version": report["planner_version"],
        "classic_pairs": classic_pairs,
        "classic_matches": 2 * classic_pairs,
        "completed_decision_timing": decision_timing(timing),
        "classic_outcomes": {
            "wins": classic["gnn_wins"], "draws": classic["draws"],
            "losses": classic["planner_wins"], "turn_limits": classic["truncated"],
        },
        "max_unit_turns": max_turns,
        "max_actions_per_unit_turn": max_actions,
        "strict_choices": True,
        "classic_replay": replay,
        # Matching counterfactuals detect disclosure. They cannot rule out
        # reads whose results never affect a policy input.
        "pending_evidence": (["hidden_state_reads"] if replay else
                             ["hidden_state_reads", "replay_divergences"]),
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("report", type=Path, help="JSON output from benchmark-neural against the Planner")
    parser.add_argument("--seed", type=int, default=MATCH_SEED, help="predeclared evaluation seed")
    args = parser.parse_args(argv)
    try:
        source = args.report.read_bytes()
        audit = audit_report(json.loads(source), args.seed)
    except (OSError, ValueError, KeyError, TypeError, AttributeError) as error:
        parser.error(f"invalid BBK benchmark report: {error}")
    audit["report_sha256"] = hashlib.sha256(source).hexdigest()
    print(json.dumps(audit, indent=2))


if __name__ == "__main__":
    main()
