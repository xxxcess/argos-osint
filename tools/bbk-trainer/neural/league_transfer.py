"""Test whether frozen self-play representations help multi-step dataset exploration."""

import hashlib
import json
import math
import statistics

import torch

import dataset_sessions as sessions
from dataset_benchmark import VARIANT, load_cases
from runner import Policy, configure_torch, save_checkpoint


FIT_SEEDS = (42, 43, 44)
RANDOM_SEED = 13997
DONORS = ("imitation", "local-continued", "self-play", "planner-rematch", "league-rematch")


def evaluate_donor(held_out, challenges, model=None):
    return {
        "held_out": sessions.evaluate(held_out, model),
        "challenges": sessions.evaluate(challenges, model),
    }


def trial(donors, inputs, labels, held_out, challenges, seed):
    # Each donor is loaded through the same constructor after resetting the fit
    # seed. Only the graph and temporal tensors vary between these dense fits.
    models = {name: sessions.fit("dense", path, inputs, labels, seed) for name, path in donors.items()}
    timings = sessions.time_models(models, held_out)
    return {
        name: {**evaluate_donor(held_out, challenges, model), "p95_cpu_ms": timings[name]}
        for name, model in models.items()
    }


def compare(fixtures, checkpoints, output):
    configure_torch()
    (train, train_sources), (held_out, test_sources), challenges = sessions.session_splits(load_cases(fixtures))
    if not challenges or not held_out or not train:
        raise ValueError("league transfer requires training, held-out and challenge sessions")
    inputs, labels = sessions.training_examples(train, sessions.DATA_SEED)
    torch.manual_seed(RANDOM_SEED)
    random_path = output / "random-frozen.pt"
    save_checkpoint(Policy(VARIANT), random_path, VARIANT)
    donors = {"random": random_path, **{name: checkpoints[name] for name in DONORS}}
    rules = evaluate_donor(held_out, challenges)
    trials = {seed: trial(donors, inputs, labels, held_out, challenges, seed) for seed in FIT_SEEDS}
    report = {
        "fixtures_sha256": hashlib.sha256(fixtures.read_bytes()).hexdigest(),
        "checkpoint_sha256": {name: hashlib.sha256(path.read_bytes()).hexdigest() for name, path in donors.items()},
        "random_encoder_seed": RANDOM_SEED,
        "training_source_seeds": sorted(train_sources),
        "held_out_source_seeds": sorted(test_sources),
        "training_trajectory_seed": sessions.DATA_SEED,
        "training_decisions_per_fit": len(labels),
        "optimizer_steps_per_fit": sessions.EPOCHS * math.ceil(len(labels) / sessions.BATCH_SIZE),
        "budget_per_session": sessions.BUDGET,
        "held_out_sessions": len(held_out),
        "challenge_sessions": len(challenges),
        "available_challenge_findings": sum(sessions.oracle(session)(sessions.State())[0] for session in challenges),
        "rules": rules,
        "by_fit_seed": trials,
    }
    (output / "league-transfer.json").write_text(json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8")
    print("\n### Transfer from frozen BBK encoders\n")
    print(f"Each dense adapter fit used {len(labels):,} identical labeled decisions per seed. "
          f"Means across {len(trials)} paired fits on the same {len(held_out)} held-out synthetic sessions "
          f"and {len(challenges)} pattern challenges. Ranking latency excludes receipt computation.\n")
    print("| Donor | Verified / slot | After advance | Blocked | Unsupported | Repeats | Challenge findings | p95 ms |")
    print("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
    for name in ["rules", *donors]:
        rows = [rules] if name == "rules" else [fit[name] for fit in trials.values()]
        scores = [statistics.mean(row["held_out"][key] for row in rows) for key in (
            "verified_per_budgeted_step", "findings_after_scope_advance", "blocked_proposals",
            "unsupported_executions", "duplicate_findings",
        )]
        challenge = statistics.mean(row["challenges"]["verified_findings"] for row in rows)
        latency = "—" if name == "rules" else f"{statistics.median(row['p95_cpu_ms'] for row in rows):.3f}"
        cells = " | ".join(f"{score:.1f}" for score in scores[1:])
        print(f"| {name} | {scores[0]:.3f} | {cells} | {challenge:.1f} | {latency} |")
