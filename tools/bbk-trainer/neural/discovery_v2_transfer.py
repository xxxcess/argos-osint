#!/usr/bin/env python3
"""Zero-shot BBK Discovery V2 transfer to offline domain-probe search panels.

The input labels are generated independently of BBK. A probe represents one
eligible proposed local check; no raw files, hosts, secrets, native product
activation or real-world incident verdicts are involved. Domain labels are
revealed only after probing. This is a deliberately small candidate-ordering
abstraction, not a production Workstation or Vigil performance benchmark.
"""

import argparse
from collections import Counter, defaultdict
from dataclasses import dataclass
import hashlib
import importlib.util
import json
import math
from pathlib import Path
import random
import statistics
import time


WORKSTATION_LENSES = (
    "change_investigation", "entity_link_review", "model_readiness",
)
WORKSTATION_VARIANTS = (
    "matched-weeks", "composition-shift", "week-gap", "missing-measures",
    "shared-attributes", "disjoint-overlap", "unique-attributes", "broad-attribute",
    "held-out-baseline", "missing-holdout-class", "target-copy", "single-label",
)
VIGIL_ACTIONS = (
    "file_history", "link_host", "baseline", "applications", "destination",
    "review_job",
)
LAYOUT_SEED = 731954
CASE_COUNT = 144
SOURCES_PER_PANEL = 4
MAX_PROBES = 4
BOARD_SIZE = 14
START = (0, 0)
POLICIES = (
    "original_moe", "adapted_moe", "systematic_sweep", "adaptive_frontier",
    "domain_cues",
)
Cell = tuple[int, int]


@dataclass(frozen=True)
class Candidate:
    """Public candidate metadata; no case family or oracle result."""

    cell: Cell
    check: str
    cue: float
    work: int


@dataclass(frozen=True)
class Panel:
    """A label-segregated search panel. Only candidates enter the observation."""

    domain: str
    panel_id: str
    candidates: tuple[Candidate, ...]
    targets: frozenset[Cell]
    inaccessible_targets: int
    # Subgroups are evaluation-only; never visible to the policies.
    groups: dict[Cell, str]
    source_count: int


def sha256_file(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False)


def digest_rows(rows):
    digest = hashlib.sha256()
    for row in rows:
        digest.update((canonical(row) + "\n").encode())
    return digest.hexdigest()


def load_workstation(path):
    """Consume only held-out source cases from Rust dataset-fixture generator."""
    seen = set()
    held_out = []
    with path.open(encoding="utf-8") as source:
        for line in source:
            row = json.loads(line)
            identity = row["fixture_id"]
            if identity in seen:
                raise ValueError("duplicate Workstation source fixture")
            seen.add(identity)
            if row["version"] != 1 or row["split"] not in ("train", "held_out"):
                raise ValueError("unrecognized Workstation fixture format")
            if row["split"] == "held_out":
                if set(row["expected_lenses"]) != set(row["verified_lenses"]):
                    raise ValueError("authored Workstation labels disagree with production checks")
                if set(row["allowed_lenses"]) != set(WORKSTATION_LENSES):
                    raise ValueError("Workstation candidate schema mismatch")
                held_out.append(row)
    expected_ids = {f"{variant}-{seed}" for variant in WORKSTATION_VARIANTS for seed in range(1000, 1012)}
    if len(held_out) != CASE_COUNT or {row["fixture_id"] for row in held_out} != expected_ids:
        raise ValueError("expected the exact 144 held-out Rust fixture IDs and seeds")
    return held_out


def import_vigil_generator(path):
    """Import the existing, separately authored Watch generator without training."""
    spec = importlib.util.spec_from_file_location("vigil_transfer_scenarios", path)
    if spec is None or spec.loader is None:
        raise ValueError("Vigil generator is missing")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    if tuple(module.ACTIONS) != (*VIGIL_ACTIONS, "wait"):
        raise ValueError("Vigil action contract changed")
    return module


def workstation_cues(observation):
    """Independent cheap profile-only heuristic, not production lens execution."""
    nodes = observation["nodes"]
    date, group, code, site, amount, sequence, target, _ = nodes[1:]
    # Presence, repetition, cardinality and ordered time coverage are public
    # profile facts from the existing fixture. No receipt/finding/title enters.
    change = (float(0.25 <= date[7] < 0.5) + amount[0] * amount[1]
              + group[0] * group[4]) / 3
    links = sum(float(0 < node[4] and 0 < node[5] < 0.5) * node[0]
                for node in (code, site)) / 2
    readiness = (target[0] * float(target[3] > 0) * (1 - target[6])
                 + sequence[0] * sequence[8]) / 2
    return dict(zip(WORKSTATION_LENSES, (change, links, readiness), strict=True))


def vigilance_cues(events, generator):
    """Use the existing causal bounded observation window; no scenario label."""
    focus = events[-1]
    history = [row for _, _, row in generator.retained_rows(events)]

    def matches(row, key):
        return bool(focus.get(key)) and row.get(key) == focus.get(key)

    def rate(row):
        return row.get("sent", 0) / max(1, row.get("duration_ms", 0))

    def linked(row):
        return (matches(row, "host") and row["kind"] != focus["kind"]
                and row["kind"] in ("file", "request")
                and focus["at_ms"] - row["at_ms"] <= 600_000)

    same_kind = [row for row in history if row["kind"] == focus["kind"]]
    files = [row for row in same_kind if row["kind"] == "file"]
    prior_rates = [rate(row) for row in same_kind if matches(row, "subject")
                   and row["kind"] == "interface" and row.get("duration_ms", 0)]
    change = (rate(focus) / max(1e-9, statistics.median(prior_rates))
              if prior_rates else 0.0)
    prior_ip = [row for row in same_kind if matches(row, "ip")]
    review = sum(matches(row, "subject") and matches(row, "host")
                 for row in same_kind if row["kind"] == "request")
    return {
        "file_history": float(any(matches(row, "sha256") or matches(row, "subject")
                                  for row in files)),
        "link_host": float(any(linked(row) for row in history)),
        "baseline": min(1.0, max(0.0, math.log2(max(1.0, change)) / 4)),
        "applications": float((focus["kind"] == "socket" and not focus.get("app"))
                              or bool(prior_ip and any(not matches(row, "app") for row in prior_ip))),
        "destination": float(bool(focus.get("host") or focus.get("ip"))
                             and not any(matches(row, "host") or matches(row, "ip") for row in same_kind)),
        "review_job": min(1.0, review / 2),
    }, len(history) + 1


def candidate_location(source_slot, check_slot):
    # Abstract ordered sources on x, public check categories on y. Coordinates
    # are fixed by position and check contract, not selected by oracle labels.
    return (3 * (source_slot + 1), 2 * (check_slot + 1))


def bundle_panel(domain, panel_index, rows, generator=None):
    candidates, targets, groups = [], set(), {}
    inaccessible = 0
    for source_slot, row in enumerate(rows):
        if domain == "workstation":
            if row["split"] != "held_out":
                raise ValueError("training fixture reached the transfer evaluator")
            final = row["observations"][-1]
            if (len(final["nodes"]) != 9 or any(len(node) != 12 for node in final["nodes"])
                    or len(final["candidate_sets"]) != 3
                    or {item["lens"] for item in final["candidate_sets"]} != set(WORKSTATION_LENSES)
                    or any(type(item["eligible"]) is not bool for item in final["candidate_sets"])):
                raise ValueError("Workstation fixture node/candidate schema mismatch")
            checks = WORKSTATION_LENSES
            allowed = {item["lens"] for item in final["candidate_sets"] if item["eligible"] is True}
            cues = workstation_cues(final)
            cost = int(final["rows"])
            truth = set(row["verified_lenses"])
            group = row["family"]
        elif domain == "vigil":
            if row["split"] != "holdout" or generator is None:
                raise ValueError("training episode reached the transfer evaluator")
            checks = VIGIL_ACTIONS
            events = row["observations"]
            allowed = {action for action, eligible in zip(generator.ACTIONS, generator.eligible(events[-1]), strict=True)
                       if eligible and action != "wait"}
            cues, cost = vigilance_cues(events, generator)
            truth = {row["desired_action"]} - {"wait"}
            group = events[-1]["kind"]
        else:
            raise ValueError("unknown transfer domain")
        if not truth <= set(checks) or not allowed <= set(checks) or cost <= 0:
            raise ValueError("invalid source fixture eligibility, label, or work proxy")
        inaccessible += len(truth - allowed)
        for check_slot, check in enumerate(checks):
            if check not in allowed:
                continue
            cell = candidate_location(source_slot, check_slot)
            public = Candidate(cell, check, float(cues[check]), cost)
            candidates.append(public)
            groups[cell] = group
            if check in truth:
                targets.add(cell)
    if len(candidates) > 12 or len({c.cell for c in candidates}) != len(candidates):
        raise ValueError("transfer candidate panel exceeds the BBK shortlist")
    return Panel(domain, f"{domain}-{panel_index}", tuple(candidates),
                 frozenset(targets), inaccessible, groups, len(rows))


def make_panels(domain, rows, generator=None):
    # Fix a disjoint, reproducible shuffle independent of labels and model outputs.
    order = list(range(len(rows)))
    random.Random(f"{LAYOUT_SEED}/{domain}").shuffle(order)
    return [bundle_panel(domain, i // SOURCES_PER_PANEL,
                         [rows[index] for index in order[i:i + SOURCES_PER_PANEL]], generator)
            for i in range(0, len(order), SOURCES_PER_PANEL)]


def distance(first, second):
    return abs(first[0] - second[0]) + abs(first[1] - second[1])


def make_observation(candidates, inspected, hits, cursor, game):
    """Build the actual V4 input shape from public candidates and revealed results.

    Workstation/Vigil candidate checks can be invoked remotely/local-scope, so
    unlike BBK traversal all remaining candidates are legal directly. A probe
    observes precisely one check (not a physical LOS radius). We preserve
    existing actor, history, discovered-target and move-candidate encoding.
    """
    if not set(hits) <= set(inspected):
        raise ValueError("known hits must have been inspected before observation")
    legal = tuple(candidate for candidate in candidates if candidate.cell not in inspected)
    if not legal:
        raise ValueError("no remaining candidates")
    actor = {
        "id": 1, "team": "P1", "kind": "knight", "cell": list(cursor),
        "alive": True, "health": 10, "shield": 0, "ap": 5, "free_steps": 0,
        "attacks": 0, "fright": "none", "field": {},
    }
    known = {START, *inspected}
    actions = [{"kind": "move", "cell": {"x": c.cell[0], "y": c.cell[1]},
                "ap_cost": 1, "route_steps": distance(cursor, c.cell)} for c in legal]
    board = {
        "mode": "discovery", "hour": 12, "sight_radius": 0,
        "completed_turns": len(inspected), "scores": [len(hits), 0],
        "visible_cells": [list(cursor)], "known_cells": [list(c) for c in sorted(known)],
        "control_zone": [list(c) for c in sorted(hits)], "structures": [],
        "last_seen": [], "last_seen_bombs": [],
    }
    return {"event": "decision", "game": game,
            "observation": {"ruleset": 4, "unit": actor, "units": [actor],
                            "board": board, "bombs": []}, "actions": actions}, legal


def baseline_pick(policy, row, legal):
    board = row["observation"]["board"]
    cursor = tuple(row["observation"]["unit"]["cell"])
    hits = tuple(tuple(cell) for cell in board["control_zone"])
    if policy == "systematic_sweep":
        score = lambda c: (c.cell[0], c.cell[1])
    elif policy == "adaptive_frontier":
        # Concentrate near confirmed evidence; otherwise move to the nearest
        # feasible unprobed candidate. Same public geometry and history as MoE.
        score = lambda c: (min((distance(c.cell, hit) for hit in hits),
                               default=distance(c.cell, cursor)),
                           distance(c.cell, cursor), c.cell)
    elif policy == "domain_cues":
        # Stronger contextual reference: use public raw-domain profile/history
        # cues not represented by the BBK spatial adapter. Not input-matched.
        score = lambda c: (-c.cue, distance(c.cell, cursor), c.cell)
    else:
        raise ValueError("unknown baseline")
    return min(range(len(legal)), key=lambda i: score(legal[i]))


def run_panel(panel, policy, game, model=None):
    if model is not None:
        model.reset()
    inspected, hits = set(), set()
    cursor = START
    decisions, costs, elapsed_ms, cpu_ms = [], [], [], []
    curve = []
    for step in range(MAX_PROBES):
        if len(inspected) == len(panel.candidates):
            break
        row, legal = make_observation(panel.candidates, inspected, hits, cursor, game)
        start = time.perf_counter_ns()
        cpu_start = time.process_time_ns()
        pick = model.pick(row) if model is not None else baseline_pick(policy, row, legal)
        cpu_ms.append((time.process_time_ns() - cpu_start) / 1e6)
        elapsed_ms.append((time.perf_counter_ns() - start) / 1e6)
        if type(pick) is not int or not 0 <= pick < len(legal):
            raise ValueError("policy emitted a nonfeasible search action")
        chosen = legal[pick]
        if chosen.cell in inspected:
            raise ValueError("duplicate inspection")
        # The only oracle call: reveal the selected check result, never others.
        inspected.add(chosen.cell)
        found = chosen.cell in panel.targets
        if found:
            hits.add(chosen.cell)
        decisions.append({"cell": list(chosen.cell), "group": panel.groups[chosen.cell],
                          "check": chosen.check, "hit": found})
        costs.append(chosen.work)
        cursor = chosen.cell
        curve.append(len(hits))
    # Continue to report equal budget checkpoints if a panel exhausts legal checks.
    curve += [len(hits)] * (MAX_PROBES - len(curve))
    return {"panel_id": panel.panel_id, "available_targets": len(panel.targets),
            "inaccessible_targets": panel.inaccessible_targets,
            "feasible_candidates": len(panel.candidates), "sources": panel.source_count,
            "actions": len(inspected), "hits": len(hits), "hit_curve": curve,
            "work_proxy": sum(costs), "decision_wall_ms": elapsed_ms,
            "decision_cpu_ms": cpu_ms, "first_hit_action": next((i + 1 for i, d in enumerate(decisions) if d["hit"]), None),
            "decisions": decisions}


def ratio(numerator, denominator):
    return numerator / denominator if denominator else None


def p95(values):
    return sorted(values)[math.ceil(0.95 * len(values)) - 1] if values else None


def summarize(records):
    hits = sum(row["hits"] for row in records)
    targets = sum(row["available_targets"] for row in records)
    all_targets = targets + sum(row["inaccessible_targets"] for row in records)
    actions = sum(row["actions"] for row in records)
    work = sum(row["work_proxy"] for row in records)
    present = [row for row in records if row["available_targets"]]
    timely = [row["first_hit_action"] for row in records if row["first_hit_action"] is not None]
    all_decisions = [d for row in records for d in row["decisions"]]
    cpu = [value for row in records for value in row["decision_cpu_ms"]]
    wall = [value for row in records for value in row["decision_wall_ms"]]
    return {"panels": len(records), "sources": sum(row["sources"] for row in records),
            "actions": actions, "feasible_candidates": sum(row["feasible_candidates"] for row in records),
            "available_targets": targets, "inaccessible_targets": all_targets - targets,
            "hits": hits, "missed_available": targets - hits,
            "recall_feasible": ratio(hits, targets), "recall_all": ratio(hits, all_targets),
            "hits_per_action": ratio(hits, actions), "nonproductive_actions": actions - hits,
            "panels_with_any_hit": sum(bool(row["hits"]) for row in present),
            "positive_panels": len(present), "zero_target_panels": len(records) - len(present),
            "actions_until_first_hit_median_hit_panels_only": statistics.median(timely) if timely else None,
            "hit_recall_curve": {str(i + 1): ratio(sum(r["hit_curve"][i] for r in records), targets)
                                 for i in range(MAX_PROBES)},
            "work_proxy": work, "hits_per_work_unit": ratio(hits, work),
            "decision_cpu_ms_total": sum(cpu), "decision_cpu_ms_p95": p95(cpu),
            "decision_wall_ms_total": sum(wall), "decision_wall_ms_p95": p95(wall),
            "ineligible_actions": 0, "duplicate_actions": 0,
            "decision_count": len(all_decisions)}


def subgroup_metrics(panels, records):
    by_group = defaultdict(Counter)
    by_check = defaultdict(Counter)
    by_density = defaultdict(list)
    for panel, record in zip(panels, records, strict=True):
        density = "zero" if not panel.targets else "one" if len(panel.targets) == 1 else "multiple"
        by_density[density].append(record)
        decisions = {tuple(d["cell"]): d for d in record["decisions"]}
        for candidate in panel.candidates:
            for group in (by_group[panel.groups[candidate.cell]], by_check[candidate.check]):
                group["feasible_candidates"] += 1
                group["available_targets"] += int(candidate.cell in panel.targets)
                if candidate.cell in decisions:
                    group["actions"] += 1
                    group["hits"] += int(decisions[candidate.cell]["hit"])

    def rates(groups):
        return {g: {**v, "recall": ratio(v["hits"], v["available_targets"]),
                    "hits_per_action": ratio(v["hits"], v["actions"])} for g, v in sorted(groups.items())}
    return {"source_group": rates(by_group), "check": rates(by_check),
            "panel_target_density": {g: summarize(v) for g, v in sorted(by_density.items())}}


def paired(left, right):
    if len(left) != len(right) or any(a["panel_id"] != b["panel_id"] for a, b in zip(left, right, strict=True)):
        raise ValueError("unmatched transfer comparison")
    deltas = [b["hits"] - a["hits"] for a, b in zip(left, right, strict=True)]
    return {"adapted_more_hits_panels": sum(d > 0 for d in deltas),
            "adapted_fewer_hits_panels": sum(d < 0 for d in deltas),
            "equal_hit_panels": sum(d == 0 for d in deltas), "net_hits": sum(deltas)}


def evaluate_domain(domain, panels, models):
    arms, details = {}, {}
    for policy in POLICIES:
        outcomes = [run_panel(panel, policy, game, models.get(policy))
                    for game, panel in enumerate(panels, 1)]
        arms[policy] = {**summarize(outcomes), "subgroups": subgroup_metrics(panels, outcomes)}
        details[policy] = outcomes
    return {"metrics": arms,
            "matched_adapted_vs_original": paired(details["original_moe"], details["adapted_moe"]),
            "matched_adapted_vs_frontier": paired(details["adaptive_frontier"], details["adapted_moe"]),
            "matched_adapted_vs_sweep": paired(details["systematic_sweep"], details["adapted_moe"]),
            "outcomes": details,
            "domain": domain}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dataset-fixtures", type=Path, required=True)
    parser.add_argument("--original", type=Path, required=True)
    parser.add_argument("--adapted", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--moe-report", type=Path, required=True,
                        help="The successful same-source Discovery V2 MoE report")
    parser.add_argument("--source-sha", required=True)
    parser.add_argument("--vigil-generator", type=Path, default=Path(__file__).resolve().parents[2] / "watch-trainer/scenarios.py")
    args = parser.parse_args()
    if len(args.source_sha) != 40 or any(c not in "0123456789abcdef" for c in args.source_sha):
        raise ValueError("source SHA must be a full lowercase Git commit ID")
    from discovery_v2_moe import ADAPTED, SearchPolicy, require_source, verify_pack
    from runner import configure_torch
    import torch
    configure_torch()
    require_source(args.source_sha)
    original, adapted = sha256_file(args.original), sha256_file(args.adapted)
    if original == adapted:
        raise ValueError("adapted and original checkpoint digests are identical")
    report_before = sha256_file(args.moe_report)
    provenance_report = json.loads(args.moe_report.read_text(encoding="utf-8"))
    _, packaged_checkpoint, provenance = verify_pack(args.moe_report.parent, args.source_sha)
    if (packaged_checkpoint.resolve() != args.original.resolve()
            or (args.moe_report.parent / ADAPTED).resolve() != args.adapted.resolve()
            or provenance_report["source"] != args.source_sha
            or provenance_report["checkpoint_sha256"] != original
            or provenance_report["candidate_checkpoint_sha256"] != adapted
            or provenance_report["pack_manifest_sha256"] != provenance["pack_manifest_sha256"]):
        raise ValueError("transfer checkpoint digests or source differ from validated MoE experiment")
    if args.output.resolve() in {path.resolve() for path in (
            args.original, args.adapted, args.moe_report, args.dataset_fixtures, args.vigil_generator)}:
        raise ValueError("transfer output may not overwrite the inputs")
    workstation_rows = load_workstation(args.dataset_fixtures)
    generator = import_vigil_generator(args.vigil_generator)
    # Choose from the existing synthetic holdout without conditioning on label.
    indices = list(range(generator.SPLITS["holdout"][1]))
    random.Random(f"{LAYOUT_SEED}/vigil-case-subset").shuffle(indices)
    indices = indices[:CASE_COUNT]
    vigil_rows = [generator.episode("holdout", index) for index in indices]
    models = {"original_moe": SearchPolicy(args.original), "adapted_moe": SearchPolicy(args.adapted)}
    report = {
        "schema": "fleetworks-discovery-v2-transfer-v1", "source_sha": args.source_sha,
        "layout_seed": LAYOUT_SEED, "max_probes_per_panel": MAX_PROBES,
        "checkpoints": {"original_sha256": original, "adapted_sha256": adapted,
                        "moe_report_sha256": report_before,
                        "pack_manifest_sha256": provenance["pack_manifest_sha256"]},
        "inputs": {"workstation_fixture_file_sha256": sha256_file(args.dataset_fixtures),
                   "workstation_held_out_rows_sha256": digest_rows(workstation_rows),
                   "workstation_fixture_generator_sha256": sha256_file(
                       Path(__file__).resolve().parents[1] / "src/dataset_fixture.rs"),
                   "vigil_generator_sha256": sha256_file(args.vigil_generator),
                   "vigil_selected_holdout_indices": indices,
                   "vigil_selected_rows_sha256": digest_rows(vigil_rows),
                   "evaluator_sha256": sha256_file(Path(__file__))},
        "torch": str(torch.__version__), "cpu_threads": torch.get_num_threads(),
        "limits": [
            "Synthetic domain fixtures, not real customer/operational data. Existing open held-out fixture families are not a sealed new qualification panel.",
            "Workstation labels are independently authored lens utility labels checked by the Rust fixture generator against production stages; Vigil labels are existing synthetic desired check actions or Wait, not threat verdicts or native check results.",
            "No training on these domain cases. The actual BBK hybrid MoE checkpoints choose eligible, one-check-at-a-time search candidates with frozen weights and fresh memory per panel.",
            "The V4 adapter uses a 14x14 abstract ordered source/check grid, direct reachable probes and only inspected results, not BBK physical adjacent steps or radius-two sensing. No target count or coordinates enter the policy before successful inspection.",
            "Systematic sweep and adaptive frontier are input-matched spatial references. Domain cues see additional cheap source profile/causal-window metadata and are a contextual, not input-matched reference.",
            "Work units are rows examined (Workstation) and retained observations plus focus (Vigil), not measured native check latency or resource consumption. CPU/wall metrics time Python scorer selection only.",
            "Fixed four-check budget, no exhaustive map requirement; no model is selected for runtime, no products or checkpoints are activated. A transfer gain here would justify only further independent native evaluation.",
        ],
        "domains": {"workstation": evaluate_domain("workstation", make_panels("workstation", workstation_rows), models),
                    "vigil": evaluate_domain("vigil", make_panels("vigil", vigil_rows, generator), models)},
    }
    require_source(args.source_sha)
    if (sha256_file(args.original) != original or sha256_file(args.adapted) != adapted
            or sha256_file(args.moe_report) != report_before):
        raise ValueError("checkpoint or MoE experiment report changed during transfer evaluation")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2, sort_keys=True, allow_nan=False) + "\n", encoding="utf-8")
    # Print a compact actual result for reproducible CI job logs even if download
    # of individual report artifacts is unavailable.
    receipt = {"schema": report["schema"], "source_sha": report["source_sha"],
               "report_sha256": sha256_file(args.output), "checkpoints": report["checkpoints"],
               "domains": {domain: {"policies": {policy: {k: m[k] for k in (
                   "actions", "available_targets", "inaccessible_targets", "hits", "recall_feasible", "hits_per_action",
                   "work_proxy", "decision_cpu_ms_p95", "decision_wall_ms_p95")}
                   for policy, m in entry["metrics"].items()},
                   "paired": entry["matched_adapted_vs_original"],
                   "neural_subgroups": {policy: {
                       key: {name: {k: metric.get(k, 0) for k in ("available_targets", "actions", "hits")}
                             for name, metric in groups.items()}
                       for key, groups in entry["metrics"][policy]["subgroups"].items()}
                       for policy in ("original_moe", "adapted_moe")}}
                   for domain, entry in report["domains"].items()}}
    print("BBK_DISCOVERY_V2_TRANSFER_RECEIPT " + canonical(receipt), flush=True)


if __name__ == "__main__":
    main()
