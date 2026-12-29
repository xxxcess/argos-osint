#!/usr/bin/env python3
"""Offline Discovery V2 adaptation of the actual packaged Fleetworks hybrid MoE.

The packaged checkpoint and worker stay untouched. The candidate has the same
architecture and starts from the exact packaged tensors, not random weights.
Only train-split observation/teacher rows are used for fine-tuning; held-out
maps are generated independently by the BBK engine, with no teacher or hidden
target coordinates sent to either policy. The candidate is never installed.
"""

import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import random
import statistics
import subprocess
import sys
import time

NEURAL = Path(__file__).resolve().parent
FAMILIES = ("clustered", "sparse", "trail", "mixed")
CONTROLS = ("random", "serpentine", "adaptive")
PACK_RELATIVE = Path("workstation-models/models/bbk")
CHECKPOINT = "fleetworks-moe.pt"
ADAPTED = "fleetworks-discovery-v2-adapted.pt"
TRAINING = "fleetworks-discovery-v2-training.jsonl"
BASELINE_MATCHES = "fleetworks-discovery-v2-baseline-matches.json"
ADAPTED_MATCHES = "fleetworks-discovery-v2-adapted-matches.json"
REPORT = "fleetworks-discovery-v2-moe.json"
VARIANT = "cnn-gnn-gru-tcn"
TRAIN_SEED = 73131
HELD_OUT_SEED = 83969
FIT_SEED = 20261225
LEARNING_RATE = 0.0003
TRAIN_DOMAIN = 0x8F38_729B_45A1_7C21
HELD_OUT_DOMAIN = 0xE85A_2C16_78D3_1FB9
UINT64_MASK = (1 << 64) - 1
SEED_STEP = 0x9E37_79B9_7F4A_7C15


def scenario_seed(seed, game, *, held_out):
    """Independently verify the engine's domain-separated SplitMix64 schedule."""
    domain = HELD_OUT_DOMAIN if held_out else TRAIN_DOMAIN
    value = ((seed ^ domain ^ ((game * SEED_STEP) & UINT64_MASK)) + SEED_STEP) & UINT64_MASK
    value = ((value ^ (value >> 30)) * 0xBF58_476D_1CE4_E5B9) & UINT64_MASK
    value = ((value ^ (value >> 27)) * 0x94D0_49BB_1331_11EB) & UINT64_MASK
    return value ^ (value >> 31)


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def require(condition, message):
    if not condition:
        raise ValueError(message)


def read_json(path):
    with path.open(encoding="utf-8") as handle:
        return json.load(handle)


def write_json(path, value):
    path.write_text(json.dumps(value, indent=2, allow_nan=False) + "\n", encoding="utf-8")


def require_source(source):
    require(
        isinstance(source, str) and len(source) == 40 and all(c in "0123456789abcdef" for c in source),
        "source must be the complete checked-out Git revision",
    )
    actual = subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=NEURAL, text=True
    ).strip()
    require(actual == source, "Discovery V2 checkout differs from requested source")


def verify_pack(output, source):
    pack = output / PACK_RELATIVE
    manifest_path = pack / "manifest.json"
    manifest = read_json(manifest_path)
    checkpoint = pack / CHECKPOINT
    checkpoint_digest = sha256(checkpoint)
    require(
        (manifest["source"], manifest["model"], manifest["checkpoint"], manifest["checkpoint_sha256"])
        == (source, "Fleetworks MoE", CHECKPOINT, checkpoint_digest),
        "Discovery V2 must start from the exact packaged hybrid checkpoint for this source",
    )
    worker_digests = {}
    names = ["runner.py", "features.py", "decision_head.py"]
    telemetry = pack / "cloud_telemetry.py"
    require(not telemetry.is_symlink(), "unexpected telemetry symlink")
    if "cloud_telemetry_sha256" in manifest:
        require(telemetry.is_file() and sha256(telemetry) == manifest["cloud_telemetry_sha256"],
                "packaged telemetry digest mismatch")
        names.append(telemetry.name)
    else:
        require(not telemetry.exists(), "undeclared telemetry module")
    for name in names:
        worker_digest = sha256(pack / name)
        require(worker_digest == sha256(NEURAL / name), f"packaged worker source mismatch: {name}")
        worker_digests[name] = worker_digest
    require(manifest["checkpoint_version"] == 1, "unexpected checkpoint format")
    require(manifest["head_fit"]["head"] == "hybrid", "pack manifest does not describe hybrid MoE")
    return pack, checkpoint, {
        "source": source,
        "checkpoint_sha256": checkpoint_digest,
        "pack_manifest_sha256": sha256(manifest_path),
        "worker_sha256": worker_digests,
        "primary_pack_seed": manifest["primary_seed"],
    }


def validate_observation(row, *, training=False):
    """Verify the shared search encoding's observed-only invariants.

    This is not a replacement for engine-side privacy/visibility tests. The
    upstream V4 frame builder remains the only model input adapter.
    """
    require(row["event"] == "decision", "unexpected Discovery V2 observation event")
    require(training == ("teacher" in row), "teacher label crosses the training boundary")
    for key in ("critic_state", "hidden_targets", "target_cells", "truth"):
        require(key not in row, f"search observation carried private {key}")
    view = row["observation"]
    board = view["board"]
    require(view["ruleset"] == 4 and board["mode"] == "discovery",
            "expected a V4 Discovery observation")
    require(set(map(tuple, board["control_zone"])) <= set(map(tuple, board["known_cells"])),
            "an undiscovered target coordinate escaped the inspected-cell mask")
    require(1 <= len(row["actions"]) <= 12, "search action shortlist is not bounded")
    if training:
        teacher = row["teacher"]
        require(type(teacher) is int and 0 <= teacher < len(row["actions"]),
                "illegal Discovery V2 teacher index")


class SearchPolicy:
    """Stateful offline inference adapter for independent domain-transfer tests.

    `score(row)` advances temporal memory once and returns legal action logits
    in the supplied candidate order; `pick(row)` does the same and returns the
    greedy legal index. Call only one per accepted decision. Reset between
    episodes. No labels, oracle targets, or model-specific substitute features
    may enter the existing V4 observation interface.
    """

    def __init__(self, checkpoint):
        import torch
        from runner import COMBINED_VARIANT, load_checkpoint
        self.torch = torch
        self.policy = load_checkpoint(Path(checkpoint), COMBINED_VARIANT).eval()
        require(self.policy.head == "hybrid", "transfer requires an actual packaged hybrid MoE")
        self.reset()

    def reset(self):
        self.game = None
        self.memory = {}

    def score(self, row):
        from features import Frame, build_frame
        from runner import unit_key
        validate_observation(row)
        game, unit = unit_key(row)
        if game != self.game:
            self.reset()
            self.game = game
        with self.torch.inference_mode():
            frame = Frame(*(field.unsqueeze(0) for field in build_frame(row)))
            logits, state = self.policy(frame, 1, self.memory.get(unit))
            legal = logits[0, :len(row["actions"])]
            require(self.torch.isfinite(legal).all().item(), "non-finite legal policy score")
            if state is not None:
                self.memory[unit] = state
            return tuple(legal.tolist())

    def pick(self, row):
        scores = self.score(row)
        return max(range(len(scores)), key=scores.__getitem__)


def generate_training(trainer, data, *, games, seed, budget):
    command = [str(trainer), "discovery-v2-training", "--games", str(games),
               "--seed", str(seed), "--budget", str(budget)]
    with data.open("w", encoding="utf-8") as handle:
        subprocess.run(command, stdout=handle, check=True, timeout=120)
    counts = Counter()
    records = 0
    with data.open(encoding="utf-8") as handle:
        for line in handle:
            row = json.loads(line)
            validate_observation(row, training=True)
            counts[row["game"]] += 1
            records += 1
    require(set(counts) == set(range(games)) and records > 0,
            "training export did not contain the requested distinct games")
    require(all(0 < count <= budget for count in counts.values()),
            "training export exceeded the declared episode action budget")
    return records


def fit_candidate(checkpoint, data, adapted, *, epochs, seed):
    import torch
    from runner import (
        COMBINED_VARIANT, batches, load_checkpoint, load_training, pass_sequences,
        save_checkpoint,
    )
    torch.manual_seed(seed)
    rng = random.Random(seed)
    frames, labels, sequences = load_training(data)
    original = load_checkpoint(checkpoint, COMBINED_VARIANT).eval().requires_grad_(False)
    policy = load_checkpoint(checkpoint, COMBINED_VARIANT)
    require(original.head == policy.head == "hybrid", "fine-tune requires the packaged hybrid head")
    require(all(torch.equal(value, policy.state_dict()[name])
                for name, value in original.state_dict().items()), "candidate did not clone pack")
    with torch.inference_mode():
        initial = pass_sequences(original, frames, labels, batches(sequences, random.Random(seed)))
    # Full cloned model, lower LR than the original recipe. This is research
    # adaptation of the encoder and head, not a production or promotion fit.
    policy.train().requires_grad_(True)
    optimizer = torch.optim.AdamW(policy.parameters(), lr=LEARNING_RATE)
    epoch_stats = []
    start = time.monotonic()
    for epoch in range(1, epochs + 1):
        stats = pass_sequences(policy, frames, labels, batches(sequences, rng), optimizer)
        epoch_stats.append(stats)
        print(f"Discovery V2 adaptation epoch {epoch}/{epochs}: loss {stats['mean_loss']:.4f}",
              file=sys.stderr, flush=True)
    seconds = time.monotonic() - start
    policy.eval()
    with torch.inference_mode():
        final = pass_sequences(policy, frames, labels, batches(sequences, random.Random(seed)))
    changed = [name for name, value in original.state_dict().items()
               if not torch.equal(value, policy.state_dict()[name])]
    require(bool(changed) and sum(item["optimizer_steps"] for item in epoch_stats) > 0,
            "candidate was not trained")
    require(all(torch.isfinite(value).all().item() for value in policy.state_dict().values()),
            "candidate contains a non-finite parameter")
    save_checkpoint(policy, adapted, COMBINED_VARIANT)
    reloaded = load_checkpoint(adapted, COMBINED_VARIANT)
    require(reloaded.head == policy.head and all(
        torch.equal(value, reloaded.state_dict()[name])
        for name, value in policy.state_dict().items()), "candidate checkpoint roundtrip failed")
    return {
        "variant": COMBINED_VARIANT,
        "head": "hybrid",
        "adaptation": "full-model supervised imitation from exact packaged hybrid checkpoint",
        "seed": seed,
        "epochs": epochs,
        "learning_rate": LEARNING_RATE,
        "training_games": len({game for game, _ in sequences}),
        "training_records": labels.numel() - 1,
        "informative_training_decisions": final["decisions"],
        "before_training_teacher_agreement": initial["teacher_agreement"],
        "after_training_teacher_agreement": final["teacher_agreement"],
        "before_training_mean_loss": initial["mean_loss"],
        "after_training_mean_loss": final["mean_loss"],
        "epochs_stats": epoch_stats,
        "optimizer_steps": sum(item["optimizer_steps"] for item in epoch_stats),
        "training_seconds": seconds,
        "parameters": sum(p.numel() for p in policy.parameters()),
        "changed_tensors": changed,
        "torch": str(torch.__version__),
    }


def benchmark(trainer, pack, checkpoint, output, *, games, seed, budget):
    with output.open("w", encoding="utf-8") as handle:
        subprocess.run(
            [str(trainer), "discovery-v2-benchmark", "--games", str(games),
             "--seed", str(seed), "--budget", str(budget), "--python", sys.executable,
             "--worker", str(pack / "runner.py"), "--checkpoint", str(checkpoint),
             "--variant", VARIANT],
            stdout=handle, check=True, timeout=300,
        )
    return read_json(output)


def identity(episode):
    return episode["family"], episode["scenario_seed"]


def validate_episode(episode, budget):
    def integer(name):
        value = episode[name]
        require(type(value) is int and value >= 0, f"invalid episode integer {name}")
        return value
    require(episode["family"] in FAMILIES, "unknown Discovery V2 pattern family")
    integer("game")
    integer("scenario_seed")
    target_count = integer("target_count")
    found = integer("discovered")
    actions = integer("actions")
    moves = integer("moves")
    revisits = integer("revisits")
    traversable = integer("traversable_cells")
    inspected = integer("unique_inspected")
    detections = episode["detection_steps"]
    require(0 < target_count <= traversable and found <= target_count,
            "episode target counts are inconsistent")
    require(0 <= revisits <= moves <= actions <= budget and 0 < inspected <= traversable,
            "episode search metrics exceed their bounds")
    require(isinstance(detections, list) and len(detections) == found and all(
        type(step) is int and 0 <= step <= actions for step in detections
    ) and detections == sorted(detections), "episode detection history is inconsistent")
    end = episode["termination"]
    require(end in ("all_targets_found", "budget", "engine_closed"), "unknown termination")
    require((end == "all_targets_found") == (found == target_count),
            "all-target termination does not match target count")
    require(end != "budget" or actions == budget, "budget termination before action limit")


def validate_benchmark(report, *, seed, games, budget):
    expected = (1, seed, "held_out", budget, 2, games)
    actual = tuple(report[key] for key in (
        "schema", "seed", "split", "action_budget", "sensor_radius", "episodes_per_policy"))
    require(actual == expected, "benchmark receipt is not the requested held-out schedule")
    indexed = {}
    master = None
    for policy in report["policies"]:
        name = policy["policy"]
        require(name not in indexed and name in (*CONTROLS, "neural"), "unexpected policy")
        episodes = {}
        for episode in policy["episodes"]:
            validate_episode(episode, budget)
            key = identity(episode)
            require(key not in episodes, "duplicate held-out scenario")
            episodes[key] = episode
        expected_keys = {(
            FAMILIES[game % len(FAMILIES)], scenario_seed(seed, game, held_out=True)
        ): game for game in range(games)}
        require(len(episodes) == games and Counter(key[0] for key in episodes)
                == dict.fromkeys(FAMILIES, games // len(FAMILIES)),
                "held-out episode count or family balance differs from requested schedule")
        require({key: episode["game"] for key, episode in episodes.items()} == expected_keys,
                "benchmark used an unexpected held-out scenario seed or game index")
        schedule = {
            key: (episode["target_count"], episode["traversable_cells"])
            for key, episode in episodes.items()
        }
        require(master is None or master == schedule, "policies did not search identical maps")
        master = schedule
        if name == "neural":
            infer = policy["inference"]
            require(type(infer["decisions"]) is int and infer["decisions"] > 0
                    and infer["decisions"] == sum(episode["actions"] for episode in episodes.values()),
                    "actual hybrid worker did not evaluate every reported search action")
            require(type(infer["p50_round_trip_us"]) is int
                    and type(infer["p95_round_trip_us"]) is int
                    and 0 <= infer["p50_round_trip_us"] <= infer["p95_round_trip_us"],
                    "hybrid worker did not report valid timing")
        indexed[name] = (episodes, policy.get("inference"))
    require(set(indexed) == {*CONTROLS, "neural"}, "benchmark lacked the neural or control policies")
    return indexed


def pair_runs(first, second):
    """Confirm unchanged deterministic controls and exactly paired maps across fits."""
    for name in CONTROLS:
        require(first[name][0] == second[name][0], f"control {name} was not reproduced")
    before, after = first["neural"][0], second["neural"][0]
    require(set(before) == set(after), "neural evaluation scenarios differ")
    for key in before:
        require(all(before[key][field] == after[key][field]
                    for field in ("target_count", "traversable_cells")),
                "paired neural policies searched different maps")


def aggregate(episodes):
    episodes = list(episodes)
    require(bool(episodes), "cannot summarize empty episode set")
    found = sum(row["discovered"] for row in episodes)
    targets = sum(row["target_count"] for row in episodes)
    actions = sum(row["actions"] for row in episodes)
    moves = sum(row["moves"] for row in episodes)
    revisits = sum(row["revisits"] for row in episodes)
    first = [row["detection_steps"][0] for row in episodes if row["detection_steps"]]
    terminations = Counter(row["termination"] for row in episodes)
    return {
        "episodes": len(episodes),
        "targets_found": found,
        "targets_available": targets,
        "target_recall": found / targets,
        "mean_episode_recall": statistics.mean(row["discovered"] / row["target_count"] for row in episodes),
        "mean_actions": statistics.mean(row["actions"] for row in episodes),
        "targets_per_action": found / actions if actions else None,
        "mean_coverage": statistics.mean(row["unique_inspected"] / row["traversable_cells"] for row in episodes),
        "mean_first_target_action_when_found": statistics.mean(first) if first else None,
        "episodes_without_target": len(episodes) - len(first),
        "mean_revisits": statistics.mean(row["revisits"] for row in episodes),
        "revisits_per_move": revisits / moves if moves else None,
        "terminations": dict(terminations),
    }


def summarize(indexed, name):
    episodes, inference = indexed[name]
    return {
        "aggregate": aggregate(episodes.values()),
        "families": {
            family: aggregate(row for row in episodes.values() if row["family"] == family)
            for family in FAMILIES
        },
        "inference": inference,
    }


def paired_improvement(first, second):
    baseline, candidate = first["neural"][0], second["neural"][0]
    results = {}
    for group in ("aggregate", *FAMILIES):
        keys = [key for key in baseline if group == "aggregate" or key[0] == group]
        differences = [
            candidate[key]["discovered"] - baseline[key]["discovered"] for key in keys
        ]
        targets = sum(baseline[key]["target_count"] for key in keys)
        results[group] = {
            "episodes": len(keys),
            "recall_delta": sum(differences) / targets,
            "more_targets": sum(delta > 0 for delta in differences),
            "equal_targets": sum(delta == 0 for delta in differences),
            "fewer_targets": sum(delta < 0 for delta in differences),
            "mean_actions_delta": statistics.mean(
                candidate[key]["actions"] - baseline[key]["actions"] for key in keys),
            "mean_revisits_delta": statistics.mean(
                candidate[key]["revisits"] - baseline[key]["revisits"] for key in keys),
        }
    return results


def run_experiment(args):
    from runner import configure_torch
    configure_torch()
    trainer = args.trainer.resolve(strict=True)
    output = args.output.resolve(strict=True)
    require(0 <= args.train_seed <= UINT64_MASK and 0 <= args.held_out_seed <= UINT64_MASK,
            "seed must fit the engine's unsigned 64-bit range")
    require(args.train_seed != args.held_out_seed, "train and held-out seed must differ")
    train_seeds = [scenario_seed(args.train_seed, i, held_out=False)
                   for i in range(args.train_games)]
    eval_seeds = [scenario_seed(args.held_out_seed, i, held_out=True)
                  for i in range(args.held_out_games)]
    require(len(set(train_seeds)) == args.train_games
            and len(set(eval_seeds)) == args.held_out_games
            and not set(train_seeds).intersection(eval_seeds), "train/evaluation scenario seed collision")
    require(args.train_games % len(FAMILIES) == args.held_out_games % len(FAMILIES) == 0,
            "games must be balanced across all four pattern families")
    require_source(args.source)
    pack, checkpoint, provenance = verify_pack(output, args.source)
    data = output / TRAINING
    adapted = output / ADAPTED
    baseline_path = output / BASELINE_MATCHES
    candidate_path = output / ADAPTED_MATCHES
    for path in (data, adapted, baseline_path, candidate_path, output / REPORT):
        # Protect all existing pack files against accidental aliases.
        require(path.resolve() != checkpoint.resolve() and pack.resolve() not in path.resolve().parents,
                "experimental output aliases the packaged checkpoint")
    records = generate_training(trainer, data, games=args.train_games, seed=args.train_seed,
                                budget=args.budget)
    training_digest = sha256(data)
    fit = fit_candidate(checkpoint, data, adapted, epochs=args.epochs, seed=FIT_SEED)
    require(fit["training_games"] == args.train_games and fit["training_records"] == records,
            "fine-tuning did not consume the validated teacher corpus")
    candidate_digest = sha256(adapted)
    require(candidate_digest != provenance["checkpoint_sha256"],
            "candidate digest matches the untouched package")
    schedule = dict(seed=args.held_out_seed, games=args.held_out_games, budget=args.budget)
    baseline_report = benchmark(trainer, pack, checkpoint, baseline_path, **schedule)
    candidate_report = benchmark(trainer, pack, adapted, candidate_path, **schedule)
    first = validate_benchmark(baseline_report, **schedule)
    second = validate_benchmark(candidate_report, **schedule)
    pair_runs(first, second)
    require(verify_pack(output, args.source)[2] == provenance,
            "packaged checkpoint or worker changed during Discovery V2 experiment")
    require(sha256(adapted) == candidate_digest and sha256(data) == training_digest,
            "candidate checkpoint or training corpus changed during evaluation")
    require_source(args.source)
    # Attach immutable provenance to raw engine artifacts too; all their original
    # per-episode outcomes are retained for independent analysis.
    for path, raw, digest in (
        (baseline_path, baseline_report, provenance["checkpoint_sha256"]),
        (candidate_path, candidate_report, candidate_digest),
    ):
        raw.update(source=args.source, checkpoint_sha256=digest,
                   pack_manifest_sha256=provenance["pack_manifest_sha256"])
        write_json(path, raw)
    policies = {name: summarize(first, name) for name in CONTROLS}
    policies["packaged_hybrid"] = summarize(first, "neural")
    policies["adapted_hybrid"] = summarize(second, "neural")
    report = {
        "schema": 1,
        **provenance,
        "candidate_checkpoint_sha256": candidate_digest,
        "training_sha256": training_digest,
        "training_seed": args.train_seed,
        "held_out_seed": args.held_out_seed,
        "train_games": args.train_games,
        "held_out_games": args.held_out_games,
        "action_budget": args.budget,
        "sensor_radius": 2,
        "families": list(FAMILIES),
        "split": {
            "training": "train seed domain",
            "evaluation": "held_out seed domain",
            "training_scenario_seeds": train_seeds,
            "held_out_scenario_seeds": eval_seeds,
            "note": "new map instances within the same four structural families; no unseen-family claim",
        },
        "fit": fit,
        "policies": policies,
        "paired_candidate_improvement": paired_improvement(first, second),
        "files": {
            "training": TRAINING,
            "candidate": ADAPTED,
            "baseline_matches": BASELINE_MATCHES,
            "baseline_matches_sha256": sha256(baseline_path),
            "candidate_matches": ADAPTED_MATCHES,
            "candidate_matches_sha256": sha256(candidate_path),
        },
        "limitations": [
            "Imitation from observation-based teacher, not reinforcement-learning optimization.",
            "Small fixed held-out schedule; results are descriptive, not a statistical significance claim.",
            "Both neural policies use greedy actions, identical architecture, and identical sensor encoding.",
            "Only target recall and efficient detection are objectives; inspected coverage is diagnostic.",
            "No product promotion or real-world transfer claim from simulator performance alone.",
        ],
    }
    write_json(output / REPORT, report)
    print("BBK_DISCOVERY_V2_MOE_RECEIPT " + json.dumps({
        "source": args.source,
        "checkpoint_sha256": provenance["checkpoint_sha256"],
        "candidate_checkpoint_sha256": candidate_digest,
        "pack_manifest_sha256": provenance["pack_manifest_sha256"],
        "training_sha256": training_digest,
        "training_seed": args.train_seed,
        "held_out_seed": args.held_out_seed,
        "train_games": args.train_games,
        "held_out_games": args.held_out_games,
        "action_budget": args.budget,
        "fit": {key: fit[key] for key in (
            "epochs", "learning_rate", "optimizer_steps", "training_seconds",
            "before_training_teacher_agreement", "after_training_teacher_agreement")},
        "policies": policies,
        "paired_candidate_improvement": report["paired_candidate_improvement"],
        "report": REPORT,
        "report_sha256": sha256(output / REPORT),
    }, separators=(",", ":"), allow_nan=False), flush=True)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--trainer", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--source", required=True)
    parser.add_argument("--train-games", type=int, default=32, choices=range(8, 65, 4))
    parser.add_argument("--held-out-games", type=int, default=24, choices=range(4, 49, 4))
    parser.add_argument("--budget", type=int, default=64, choices=range(16, 129))
    parser.add_argument("--epochs", type=int, default=3, choices=range(1, 9))
    parser.add_argument("--train-seed", type=int, default=TRAIN_SEED)
    parser.add_argument("--held-out-seed", type=int, default=HELD_OUT_SEED)
    args = parser.parse_args()
    run_experiment(args)


if __name__ == "__main__":
    main()
