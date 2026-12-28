#!/usr/bin/env python3
"""Fit and verify the Fleetworks MoE checkpoint for Embedded BBK."""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from collections import Counter
from pathlib import Path

from predictive_worker import BONUS, MAX_BRANCHES, SCORING_MODES

import torch

from architecture_benchmark import TRAINING_SEED, sha256
from learning_benchmark import MATCH_SEED, MODES, NEURAL, paired_schedule, run_report, win_cells
from runner import CHECKPOINT_VERSION, COMBINED_VARIANT, decision_rows, load_checkpoint


FIT_SEED = 42
FROZEN_FIT_SEEDS = (42, 137, 2026, 4099, 98231)
TRAINING_GAMES = 96
EPOCHS = 8
CHECKPOINT_NAME = "fleetworks-moe.pt"
PAIRED_STARTS = 72
PREDICTIVE_PAIRS = 8
PREDICTIVE_SEED = 122501
PREDICTIVE_FRESH_SEED = 921773
PREDICTIVE_FRESH_PAIRS = 24


def parse_seeds(raw):
    seeds = [int(part.strip()) for part in raw.split(",") if part.strip()]
    if not seeds or len(set(seeds)) != len(seeds):
        raise ValueError("seeds must be a non-empty list of unique integers")
    return tuple(seeds)


def fit(trainer, checkpoint, teacher_seed, *, encoder=None, fit_seed=FIT_SEED,
        games=TRAINING_GAMES, epochs=EPOCHS):
    training = checkpoint.with_suffix(".jsonl")
    with training.open("w", encoding="utf-8") as output:
        subprocess.run(
            [str(trainer), "neural-training", "--mode-suite", "all", "--games", str(games),
             "--seed", str(teacher_seed)], stdout=output, check=True,
        )
    head = "legacy" if encoder is None else "hybrid"
    command = [sys.executable, str(NEURAL / "runner.py"), "train", "--data", str(training),
               "--variant", COMBINED_VARIANT, "--checkpoint", str(checkpoint),
               "--seed", str(fit_seed), "--epochs", str(epochs)]
    if encoder is not None:
        command.extend(("--initialize", str(encoder), "--head", head))
    report = run_report(command, checkpoint.with_suffix(".json"))
    if (report["head"], report["seed"], report["epochs"], report["training_games"]) != (
        head, fit_seed, epochs, games
    ):
        raise ValueError(f"{head} fit does not match the workstation recipe")
    if encoder is not None and report["trainable_parameters"] != report["head_parameters"]:
        raise ValueError("Fleetworks MoE fit did not freeze the shared encoder")
    return training, {**report, "teacher_seed": teacher_seed, "training_sha256": sha256(training)}


def verify_encoder(encoder, checkpoint):
    base = load_checkpoint(encoder, COMBINED_VARIANT)
    promoted = load_checkpoint(checkpoint, COMBINED_VARIANT)
    if base.head is not None or promoted.head != "hybrid":
        raise ValueError("Fleetworks MoE requires the hybrid head and legacy initialization")
    promoted_state = promoted.state_dict()
    for name, value in base.state_dict().items():
        if not name.startswith("scorer.") and not torch.equal(value, promoted_state[name]):
            raise ValueError(f"Fleetworks MoE changed frozen tensor {name}")


def smoke(pack, training, checkpoint_path=None):
    with training.open(encoding="utf-8") as input_rows:
        decision = next(row for row in decision_rows(input_rows)
                        if row["observation"]["board"]["mode"] == "classic" and len(row["actions"]) > 1)
    decision.pop("teacher")
    decision["revision"] = 1
    requests = (
        decision,
        {"event": "commit", "game": decision["game"], "revision": decision["revision"]},
        {"event": "reset", "game": decision["game"]},
    )
    wire = "".join(json.dumps(request) + "\n" for request in requests)
    target_checkpoint = checkpoint_path if checkpoint_path is not None else (pack / CHECKPOINT_NAME)
    result = subprocess.run(
        [sys.executable, "-E", "-s", "-B", str(pack / "runner.py"), "serve", "--live",
         "--variant", COMBINED_VARIANT, "--checkpoint", str(target_checkpoint)],
        text=True, input=wire, stdout=subprocess.PIPE, check=True, timeout=20,
    )
    ready, choice, commit, reset = map(json.loads, result.stdout.splitlines())
    if ready != {"ready": True, "variant": COMBINED_VARIANT, "version": CHECKPOINT_VERSION}:
        raise ValueError(f"unexpected BBK live handshake: {ready}")
    selected = choice.get("selected")
    if type(selected) is not int or not 0 <= selected < len(decision["actions"]):
        raise ValueError(f"Fleetworks MoE selected an unavailable Classic action: {choice}")
    if commit != {"committed": True} or reset != {"reset": True}:
        raise ValueError(f"BBK live memory did not accept commit and reset: {commit}, {reset}")


def build_pack(trainer, output, pack, source, *, seeds=FROZEN_FIT_SEEDS):
    seeds = tuple(seeds)
    if not seeds or len(set(seeds)) != len(seeds):
        raise ValueError("seeds must be a non-empty sequence of unique integers")
    pack.mkdir(parents=True, exist_ok=True)
    for name in ("runner.py", "features.py", "decision_head.py", "cloud_telemetry.py"):
        shutil.copyfile(NEURAL / name, pack / name)
    shutil.copyfile(output / "imitated.pt", pack / "imitated.pt")

    seed_runs = []
    primary = None
    with tempfile.TemporaryDirectory(prefix="bbk-workstation-fit-") as temporary:
        temp_dir = Path(temporary)
        installed = pack / CHECKPOINT_NAME
        for index, seed in enumerate(seeds):
            encoder = temp_dir / f"imitated-seed-{seed}.pt"
            checkpoint = temp_dir / f"hybrid-seed-{seed}.pt"
            _, encoder_fit = fit(trainer, encoder, seed, fit_seed=seed)
            training, head_fit = fit(
                trainer, checkpoint, TRAINING_SEED, encoder=encoder, fit_seed=seed
            )
            verify_encoder(encoder, checkpoint)
            checkpoint_sha256 = sha256(checkpoint)
            encoder_sha256 = sha256(encoder)
            if index == 0:
                shutil.copyfile(checkpoint, installed)
                if sha256(installed) != checkpoint_sha256:
                    raise ValueError("packaged checkpoint differs from the freshly fitted checkpoint")
                smoke(pack, training, checkpoint_path=installed)
            else:
                smoke(pack, training, checkpoint_path=checkpoint)
            entry = {
                "seed": seed,
                "checkpoint_sha256": checkpoint_sha256,
                "encoder_checkpoint_sha256": encoder_sha256,
                "encoder_fit": encoder_fit,
                "head_fit": head_fit,
                "live_smoke": "classic",
            }
            seed_runs.append(entry)
            if index == 0:
                primary = entry

        manifest = {
            "source": source,
            "model": "Fleetworks MoE",
            "checkpoint": CHECKPOINT_NAME,
            "checkpoint_sha256": primary["checkpoint_sha256"],
            "cloud_telemetry_sha256": sha256(pack / "cloud_telemetry.py"),
            "checkpoint_version": CHECKPOINT_VERSION,
            "encoder_checkpoint_sha256": primary["encoder_checkpoint_sha256"],
            "training_mode_suite": "all",
            "encoder_fit": primary["encoder_fit"],
            "head_fit": primary["head_fit"],
            "live_smoke": "classic",
            "seeds": list(seeds),
            "seed_count": len(seeds),
            "primary_seed": primary["seed"],
            "seed_runs": seed_runs,
        }
    (pack / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    (output / "fleetworks-moe-seeds.json").write_text(
        json.dumps(
            {
                "source": source,
                "model": "Fleetworks MoE",
                "checkpoint_version": CHECKPOINT_VERSION,
                "seeds": list(seeds),
                "seed_count": len(seeds),
                "primary_seed": primary["seed"],
                "seed_runs": seed_runs,
            },
            indent=2,
        ) + "\n",
        encoding="utf-8",
    )


def benchmark_pack(trainer, output, pack, source):
    manifest_path = pack / "manifest.json"
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    checkpoint = pack / CHECKPOINT_NAME
    checkpoint_digest = sha256(checkpoint)
    if (manifest["source"], manifest["checkpoint"], manifest["checkpoint_sha256"]) != (
        source, CHECKPOINT_NAME, checkpoint_digest
    ):
        raise ValueError("packaged checkpoint provenance differs from the benchmark inputs")
    report_path = output / "fleetworks-moe-matches.json"
    with report_path.open("w", encoding="utf-8") as report_file:
        subprocess.run(
            [str(trainer), "benchmark-neural", "--mode-suite", "all", "--pairs", str(PAIRED_STARTS),
             "--seed", str(MATCH_SEED), "--variant", COMBINED_VARIANT, "--python", sys.executable,
             "--worker", str(pack / "runner.py"), "--checkpoint", str(checkpoint)],
            stdout=report_file, env={**os.environ, "PYTHONDONTWRITEBYTECODE": "1"}, check=True,
        )
    report = json.loads(report_path.read_text(encoding="utf-8"))
    if (report["variant"] != COMBINED_VARIANT or report["ruleset"] != 4
            or report["seed"] != MATCH_SEED or report["held_out_pairs"] != PAIRED_STARTS
            or len(report["matches"]) != 2 * PAIRED_STARTS or report["planner_version"] is None):
        raise ValueError("packaged checkpoint did not play the requested held-out planner schedule")
    schedule = paired_schedule(report)
    if Counter(start[2] for start in schedule) != dict.fromkeys(MODES, PAIRED_STARTS // len(MODES)):
        raise ValueError("packaged checkpoint did not play the same number of starts in each mode")
    if sha256(checkpoint) != checkpoint_digest:
        raise ValueError("packaged checkpoint changed during its held-out benchmark")

    report.update(source=source, checkpoint_sha256=checkpoint_digest,
                  model_pack_manifest_sha256=sha256(manifest_path))
    report_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print("## Packaged Fleetworks MoE vs. planner\n")
    print(f"Source `{source}`. Checkpoint SHA-256 `{checkpoint_digest}`.")
    p95_ms = report["inference"]["p95_round_trip_us"] / 1000
    print(f"{PAIRED_STARTS} held-out starts with both seats. CPU worker p95 round trip was {p95_ms:.3f} ms.\n")
    print("| Mode | Wins / losses / draws / turn limits |")
    print("| --- | --- |")
    matches = report["matches"]
    for mode in MODES:
        print(f"| {mode.capitalize()} | {win_cells(game for game in matches if game['mode'] == mode)} |")
    print(f"| Overall | {win_cells(matches)} |")


def benchmark_predictive(trainer, output, pack, source, *, seed=PREDICTIVE_SEED,
                         pairs=PREDICTIVE_PAIRS, scoring="new-pruned", suffix=""):
    """Evaluate the identical frozen checkpoint on both seats, varying only lookahead."""
    checkpoint = pack / CHECKPOINT_NAME
    manifest_path = pack / "manifest.json"
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    checkpoint_digest = sha256(checkpoint)
    manifest_digest = sha256(manifest_path)
    if (manifest["source"], manifest["checkpoint"], manifest["checkpoint_sha256"]) != (
            source, CHECKPOINT_NAME, checkpoint_digest):
        raise ValueError("predictive experiment pack provenance differs from benchmark inputs")
    report_path = output / f"fleetworks-moe-predictive-matches{suffix}.json"
    with report_path.open("w", encoding="utf-8") as report_file:
        subprocess.run(
            [str(trainer), "benchmark-neural", "--mode-suite", "classic-discovery",
             "--pairs", str(pairs), "--seed", str(seed),
             "--variant", COMBINED_VARIANT, "--python", sys.executable,
             "--worker", str(pack / "runner.py"), "--checkpoint", str(checkpoint),
             "--opponent-checkpoint", str(checkpoint),
             "--predictive-worker", str(NEURAL / "predictive_worker.py"),
             "--predictive-scoring", scoring],
            stdout=report_file, env={**os.environ, "PYTHONDONTWRITEBYTECODE": "1"}, check=True,
        )
    report = json.loads(report_path.read_text(encoding="utf-8"))
    if (report["variant"] != COMBINED_VARIANT or report["ruleset"] != 4
            or report["seed"] != seed or report["held_out_pairs"] != pairs
            or len(report["matches"]) != 2 * pairs
            or not report["evaluation"]["strict_choices"]):
        raise ValueError("predictive experiment did not play the requested held-out schedule")
    if Counter(start[2] for start in paired_schedule(report)) != {
            "classic": pairs // 2, "discovery": pairs // 2}:
        raise ValueError("predictive experiment did not balance modes and seats")
    replay = report["classic_replay"]
    if (replay["matches_checked"] != pairs or replay["replay_divergences"]
            or replay["visibility_divergences"]):
        raise ValueError("predictive experiment did not pass Classic replay and visibility audit")
    candidate, greedy = report["inference"], report["opponent_inference"]
    for policy in (candidate, greedy):
        work = policy["planning_work"]
        if work["root_evaluations"] != policy["decisions"]:
            raise ValueError("predictive experiment missing root evaluation receipts")
    candidate_work, greedy_work = candidate["planning_work"], greedy["planning_work"]
    if (candidate["decisions"] + greedy["decisions"]
            != sum(match["decisions"] for match in report["matches"])
            or not 0 <= candidate_work["evaluated_branches"]
            <= candidate_work["projected_branches"] <= MAX_BRANCHES * candidate["decisions"]
            or candidate_work["projected_branches"] == 0
            or scoring != "new-pruned" and candidate_work["evaluated_branches"] == 0
            or greedy_work["evaluated_branches"] != 0):
        raise ValueError("predictive experiment missing or exceeding modeled movement evaluations")
    validate_predictive_receipts(candidate_work, scoring)
    if sha256(checkpoint) != checkpoint_digest or sha256(manifest_path) != manifest_digest:
        raise ValueError("pack changed during predictive experiment")

    report.update(
        source=source, checkpoint_sha256=checkpoint_digest,
        model_pack_manifest_sha256=manifest_digest,
        policy_labels={"gnn": "predictive_moe", "opponent": "greedy_moe"},
        timing_policy_order=["predictive_moe", "greedy_moe"],
        predictive_policy={
            "depth": 2,
            "max_move_branches": MAX_BRANCHES,
            "continuation_bonus": BONUS,
            "scoring": scoring,
            "objective": ("legacy log-softmax + positive-score continuation mass"
                          if scoring == "legacy-exhaustive" else
                          "dispersion-normalized root log-softmax + bounded mass/advantage")
                         + "; heuristic, not calibrated value",
            "scope": "same-unit movement only; no hidden-state simulation, new sightings, "
                     "damage, future turns or objective score prediction",
            "timing": "identical action and turn caps; measured CPU cost; "
                      "deadline reference statistics are not decision timeouts",
            "engine_rejected_actions": 0,
        },
    )
    report_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print("\n## Predictive MoE vs. identical greedy MoE (exploratory)\n")
    print(f"Checkpoint SHA-256 `{checkpoint_digest}`, source `{source}`. "
          f"{pairs} paired starts, both seats; {scoring}.\n")
    print("| Mode | Predictive wins | Greedy wins | Draws | Turn limits |")
    print("| --- | ---: | ---: | ---: | ---: |")
    for mode in report["by_mode"]:
        print(f"| {mode['mode']} | {mode['gnn_wins']} | {mode['opponent_wins']} | "
              f"{mode['draws']} | {mode['truncated']} |")
    print("\n| Policy | Root evaluations | Branch evaluations | Round trip p95 (ms) |")
    print("| --- | ---: | ---: | ---: |")
    for name, policy in (("Predictive", candidate), ("Greedy", greedy)):
        work = policy["planning_work"]
        print(f"| {name} | {work['root_evaluations']} | {work['evaluated_branches']} | "
              f"{policy['p95_round_trip_us'] / 1000:.3f} |")
    print(f"Lookahead changed {candidate_work['changed_choices']} root choices. "
          "This small paired experiment is not promotion or release evidence.")
    # The existing CI step directs stdout into its Markdown step summary.
    # Preserve a compact, machine-readable receipt in stderr (the job log)
    # as well, so a reviewer does not need access to the binary artifact.
    receipt = {
        "source": source,
        "checkpoint_sha256": checkpoint_digest,
        "manifest_sha256": manifest_digest,
        "report_sha256": sha256(report_path),
        "seed": report["seed"],
        "held_out_pairs": report["held_out_pairs"],
        "variant": report["variant"],
        "ruleset": report["ruleset"],
        "evaluation": report["evaluation"],
        "by_mode": report["by_mode"],
        "classic_replay": replay,
        "predictive_inference": {
            **candidate,
            "planning_work": {k:v for k,v in candidate_work.items() if k != "root_receipts"},
        },
        "scoring": scoring,
        "greedy_inference": greedy,
        "matches": [{key: value for key, value in match.items() if key != "replay"}
                    for match in report["matches"]],
    }
    prefix = "BBK_PREDICTIVE_ABLATION_RECEIPT " if suffix else "BBK_PREDICTIVE_RECEIPT "
    print(prefix + json.dumps(receipt, separators=(",", ":")), file=sys.stderr, flush=True)
    return report


def validate_predictive_receipts(work, scoring):
    receipts = work["root_receipts"]
    if len(receipts) != work["root_evaluations"]:
        raise ValueError("missing predictive root receipts")
    sums = Counter()
    for row in receipts:
        projected = dict(row["projected_branches"])
        ids = row["evaluated_branch_ids"]
        greedy, selected = row["greedy"], row["selected"]
        if (len(projected) != len(row["projected_branches"])
                or len(projected) > MAX_BRANCHES or len(ids) != len(set(ids))
                or any(not 0 <= key < row["legal_count"] or count <= 0
                       for key, count in projected.items())
                or not 0 <= greedy < row["legal_count"]
                or not 0 <= selected < row["legal_count"]
                or any(i not in projected for i in ids)
                or ids and greedy not in ids
                or selected != greedy and selected not in ids):
            raise ValueError("invalid predictive root receipt")
        if scoring != "new-pruned":
            expected = set(projected) if greedy in projected else set()
            if set(ids) != expected:
                raise ValueError("exhaustive worker omitted a branch")
        count = sum(projected[i] for i in ids)
        if count != row["evaluated_branch_candidates"]:
            raise ValueError("inconsistent evaluated candidate count")
        sums.update(root_candidates=row["legal_count"], projected_branches=len(projected),
                    projected_candidates=sum(projected.values()), evaluated_branches=len(ids),
                    evaluated_branch_candidates=count, changed_choices=int(selected != greedy))
    if any(sums[k] != work[k] for k in (
            "root_candidates", "projected_branches", "projected_candidates",
            "evaluated_branches", "evaluated_branch_candidates", "changed_choices")):
        raise ValueError("predictive aggregates differ from receipts")


def benchmark_predictive_ablation(trainer, output, pack, source, prior):
    reports = {
        scoring: benchmark_predictive(
            trainer, output, pack, source, seed=PREDICTIVE_FRESH_SEED,
            pairs=PREDICTIVE_FRESH_PAIRS, scoring=scoring, suffix=f"-{scoring}"
        ) for scoring in SCORING_MODES
    }
    if len({r["checkpoint_sha256"] for r in [prior, *reports.values()]}) != 1:
        raise ValueError("predictive ablation checkpoints differ")
    schedules = [paired_schedule(r) for r in reports.values()]
    if any(schedule != schedules[0] for schedule in schedules[1:]):
        raise ValueError("predictive ablation starts differ")
    if {s[1] for s in schedules[0]} & {s[1] for s in paired_schedule(prior)}:
        raise ValueError("fresh ablation reused a previous paired start")
    exhaustive = reports["new-exhaustive"]
    pruned = reports["new-pruned"]
    e = exhaustive["inference"]["planning_work"]
    p = pruned["inference"]["planning_work"]
    def trace(work):
        return [(r["game"], r["legal_count"], r["greedy"], r["selected"],
                 r["projected_branches"]) for r in work["root_receipts"]]
    if trace(e) != trace(p):
        raise ValueError("exact pruning changed the new-score decision trace")
    if exhaustive["matches"] != pruned["matches"]:
        raise ValueError("exact pruning changed replay or match outcomes")
    if any(not set(pr["evaluated_branch_ids"]).issubset(er["evaluated_branch_ids"])
           for er, pr in zip(e["root_receipts"], p["root_receipts"], strict=True)):
        raise ValueError("exact pruning evaluated unprojected branches")
    if (p["evaluated_branches"] > e["evaluated_branches"]
            or p["evaluated_branch_candidates"] > e["evaluated_branch_candidates"]):
        raise ValueError("exact pruning increased branch work")
    print("\nFresh paired ablation: exhaustive/new-pruned choices/outcomes identical.")
    print(f"Branch evaluations: {e['evaluated_branches']} → {p['evaluated_branches']}")
    print(f"Candidate evaluations: {e['evaluated_branch_candidates']} → {p['evaluated_branch_candidates']}")
    print("\n| Scoring arm | Paired starts | Root calls | Projected branches | Evaluated branches | Evaluated candidates | Changed root choices | CPU round-trip p95 ms |")
    print("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
    for scoring, report in reports.items():
        inference = report["inference"]
        work = inference["planning_work"]
        print(f"| {scoring} | {report['held_out_pairs']} | {work['root_evaluations']} | "
              f"{work['projected_branches']} | {work['evaluated_branches']} | "
              f"{work['evaluated_branch_candidates']} | {work['changed_choices']} | "
              f"{inference['p95_round_trip_us']/1000:.3f} |")
    print("Identical new-score decisions are an exact-scoring efficiency result, not a gameplay gain. "
          "Legacy scoring is a distinct comparator; any outcome difference is exploratory.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--trainer", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--source", required=True)
    parser.add_argument("--benchmark", action="store_true", help="evaluate an existing pack against the planner")
    parser.add_argument(
        "--seeds",
        default=",".join(str(seed) for seed in FROZEN_FIT_SEEDS),
        help="comma-separated predeclared fit seeds (defaults to 5 frozen seeds)",
    )
    parser.add_argument(
        "--single-seed",
        action="store_true",
        help="run only the primary frozen seed (42) for fast smoke checks",
    )
    args = parser.parse_args()
    source = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=NEURAL, text=True).strip()
    if source != args.source:
        raise ValueError("workstation pack source differs from the checked-out revision")

    output = args.output.resolve()
    pack = output / "workstation-models" / "models" / "bbk"
    if args.benchmark:
        benchmark_pack(args.trainer.resolve(), output, pack, source)
        prior = benchmark_predictive(args.trainer.resolve(), output, pack, source)
        benchmark_predictive_ablation(args.trainer.resolve(), output, pack, source, prior)
    else:
        selected_seeds = (FIT_SEED,) if args.single_seed else parse_seeds(args.seeds)
        build_pack(args.trainer.resolve(), output, pack, source, seeds=selected_seeds)


if __name__ == "__main__":
    main()
