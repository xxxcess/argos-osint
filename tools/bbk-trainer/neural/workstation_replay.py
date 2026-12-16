#!/usr/bin/env python3
"""Replay the five frozen BBK MoE fits on the same CPU environment."""

import argparse
import json
import platform
import subprocess
import sys
import tempfile
from pathlib import Path

from workstation_pack import (
    EPOCHS,
    FROZEN_FIT_SEEDS,
    NEURAL,
    TRAINING_GAMES,
    TRAINING_SEED,
    fit,
    sha256,
    smoke,
    verify_encoder,
)


def evidence(checkpoint, report):
    # Wall time varies between otherwise identical fits. Every other fit field
    # is compared in addition to the training stream and serialized checkpoint.
    return {
        "checkpoint_sha256": sha256(checkpoint),
        "fit": {field: value for field, value in report.items() if field != "training_seconds"},
    }


def trial(trainer, directory, seed, games, epochs):
    # PyTorch includes the checkpoint basename in the archive. Each process
    # uses the same basenames, with a separate directory and fresh inputs.
    encoder = directory / f"imitated-seed-{seed}.pt"
    checkpoint = directory / f"hybrid-seed-{seed}.pt"
    _, encoder_fit = fit(trainer, encoder, seed, fit_seed=seed, games=games, epochs=epochs)
    training, head_fit = fit(
        trainer, checkpoint, TRAINING_SEED, encoder=encoder, fit_seed=seed, games=games, epochs=epochs,
    )
    verify_encoder(encoder, checkpoint)
    smoke(NEURAL, training, checkpoint_path=checkpoint)
    return {"encoder": evidence(encoder, encoder_fit), "hybrid_head": evidence(checkpoint, head_fit)}


def replay(trainer, trainer_sha256, *, smoke_only=False):
    if sha256(trainer) != trainer_sha256:
        raise ValueError("BBK trainer SHA-256 does not match the pinned artifact")

    games, epochs = (3, 1) if smoke_only else (TRAINING_GAMES, EPOCHS)
    runs = []
    for seed in FROZEN_FIT_SEEDS:
        repeats = []
        for attempt in (1, 2):
            with tempfile.TemporaryDirectory(prefix=f"bbk-replay-{seed}-{attempt}-") as temporary:
                repeats.append(trial(trainer, Path(temporary), seed, games, epochs))
        first, second = repeats
        for stage in first:
            first_fit, second_fit = first[stage]["fit"], second[stage]["fit"]
            if first_fit["training_sha256"] != second_fit["training_sha256"]:
                raise ValueError(f"seed {seed}: {stage} teacher data diverged")
            if first[stage]["checkpoint_sha256"] != second[stage]["checkpoint_sha256"]:
                raise ValueError(f"seed {seed}: {stage} checkpoint bytes diverged")
            if first_fit != second_fit:
                raise ValueError(f"seed {seed}: {stage} fit metrics diverged")
        runs.append({"seed": seed, "first": first, "second": second})

    if sha256(trainer) != trainer_sha256:
        raise ValueError("BBK trainer SHA-256 changed during replay")
    return {
        "schema_version": 1,
        "check": "bbk_workstation_fit_replay",
        "profile": "smoke" if smoke_only else "workstation",
        "trainer_sha256": trainer_sha256,
        "host": {"system": platform.system(), "machine": platform.machine()},
        "python_version": platform.python_version(),
        "training_games_per_fit": games,
        "epochs_per_fit": epochs,
        "runs": runs,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--trainer", required=True, type=Path)
    parser.add_argument("--trainer-sha256", required=True, help="Trusted SHA-256 of the trainer executable")
    parser.add_argument("--source", required=True, help="Full source revision of the Python trainer checkout")
    parser.add_argument("--smoke", action="store_true", help="Use three games and one epoch per fit")
    args = parser.parse_args()

    try:
        source = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=NEURAL, text=True).strip()
        if source != args.source:
            raise ValueError("BBK fit replay source differs from the checked-out revision")
        if subprocess.check_output(
            ["git", "status", "--porcelain", "--untracked-files=all", "--", "."], cwd=NEURAL,
        ):
            raise ValueError("BBK trainer source contains local changes")
        result = replay(args.trainer.resolve(strict=True), args.trainer_sha256, smoke_only=args.smoke)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"BBK fit replay failed: {error}", file=sys.stderr)
        return 1

    print(json.dumps({"source": source, **result}, indent=2, allow_nan=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
