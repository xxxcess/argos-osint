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

import torch

from architecture_benchmark import TRAINING_SEED, sha256
from learning_benchmark import MATCH_SEED, MODES, NEURAL, paired_schedule, run_report, win_cells
from runner import CHECKPOINT_VERSION, COMBINED_VARIANT, decision_rows, load_checkpoint


FIT_SEED = 42
TRAINING_GAMES = 96
EPOCHS = 8
CHECKPOINT_NAME = "fleetworks-moe.pt"
PAIRED_STARTS = 72


def fit(trainer, checkpoint, teacher_seed, *, encoder=None):
    training = checkpoint.with_suffix(".jsonl")
    with training.open("w", encoding="utf-8") as output:
        subprocess.run(
            [str(trainer), "neural-training", "--mode-suite", "all", "--games", str(TRAINING_GAMES),
             "--seed", str(teacher_seed)], stdout=output, check=True,
        )
    head = "legacy" if encoder is None else "hybrid"
    command = [sys.executable, str(NEURAL / "runner.py"), "train", "--data", str(training),
               "--variant", COMBINED_VARIANT, "--checkpoint", str(checkpoint),
               "--seed", str(FIT_SEED), "--epochs", str(EPOCHS)]
    if encoder is not None:
        command.extend(("--initialize", str(encoder), "--head", head))
    report = run_report(command, checkpoint.with_suffix(".json"))
    if (report["head"], report["seed"], report["epochs"], report["training_games"]) != (
        head, FIT_SEED, EPOCHS, TRAINING_GAMES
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


def smoke(pack, training):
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
    result = subprocess.run(
        [sys.executable, "-E", "-s", "-B", str(pack / "runner.py"), "serve", "--live",
         "--variant", COMBINED_VARIANT, "--checkpoint", str(pack / CHECKPOINT_NAME)],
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


def build_pack(trainer, output, pack, source):
    pack.mkdir(parents=True, exist_ok=True)
    for name in ("runner.py", "features.py", "decision_head.py"):
        shutil.copyfile(NEURAL / name, pack / name)
    shutil.copyfile(output / "imitated.pt", pack / "imitated.pt")

    with tempfile.TemporaryDirectory(prefix="bbk-workstation-fit-") as temporary:
        encoder = Path(temporary) / "imitated.pt"
        checkpoint = Path(temporary) / "hybrid.pt"
        _, encoder_fit = fit(trainer, encoder, FIT_SEED)
        training, head_fit = fit(trainer, checkpoint, TRAINING_SEED, encoder=encoder)
        installed = pack / CHECKPOINT_NAME
        shutil.copyfile(checkpoint, installed)
        checkpoint_sha256 = sha256(installed)
        if checkpoint_sha256 != sha256(checkpoint):
            raise ValueError("packaged checkpoint differs from the freshly fitted checkpoint")
        verify_encoder(encoder, installed)
        smoke(pack, training)
        manifest = {
            "source": source,
            "model": "Fleetworks MoE",
            "checkpoint": CHECKPOINT_NAME,
            "checkpoint_sha256": checkpoint_sha256,
            "checkpoint_version": CHECKPOINT_VERSION,
            "encoder_checkpoint_sha256": sha256(encoder),
            "training_mode_suite": "all",
            "encoder_fit": encoder_fit,
            "head_fit": head_fit,
            "live_smoke": "classic",
        }
    (pack / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")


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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--trainer", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--source", required=True)
    parser.add_argument("--benchmark", action="store_true", help="evaluate an existing pack against the planner")
    args = parser.parse_args()
    source = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=NEURAL, text=True).strip()
    if source != args.source:
        raise ValueError("workstation pack source differs from the checked-out revision")

    output = args.output.resolve()
    pack = output / "workstation-models" / "models" / "bbk"
    command = benchmark_pack if args.benchmark else build_pack
    command(args.trainer.resolve(), output, pack, source)


if __name__ == "__main__":
    main()
