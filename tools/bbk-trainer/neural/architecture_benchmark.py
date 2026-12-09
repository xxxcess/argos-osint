#!/usr/bin/env python3
"""Compare parameter-matched decision heads on paired BBK and dataset sessions."""

import argparse
import hashlib
import json
import statistics
import subprocess
import sys
import tempfile
from pathlib import Path

from learning_benchmark import MATCH_SEED, NEURAL, VARIANT, paired_schedule, run_report, win_cells


HEADS = ("dense", "moe", "hybrid")
SEEDS = (42, 43, 44)
TRAINING_SEED = 42031


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8"))


def sha256(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def fitted_models(args, encoder, training):
    offset = args.seed % len(HEADS)
    order = HEADS[offset:] + HEADS[:offset]
    for head in order:
        path = args.output / f"{head}.pt"
        fit = run_report(
            [sys.executable, str(NEURAL / "runner.py"), "train",
             "--data", str(training), "--variant", VARIANT, "--head", head,
             "--initialize", str(encoder), "--checkpoint", str(path),
             "--seed", str(args.seed), "--epochs", str(args.epochs)],
            args.output / f"{head}-fit.json",
        )
        if (fit["head"] != head or fit["seed"] != args.seed or fit["training_games"] != args.training_games
                or fit["trainable_parameters"] != fit["head_parameters"]):
            raise ValueError(f"{head} did not fit only its action head on the requested training games")
    for head in order:
        run_report(
            [str(args.trainer), "benchmark-neural", "--mode-suite", "all", "--pairs", str(args.pairs),
             "--seed", str(MATCH_SEED), "--variant", VARIANT, "--python", sys.executable,
             "--worker", str(NEURAL / "runner.py"), "--checkpoint", str(args.output / f"{head}.pt")],
            args.output / f"{head}-matches.json",
        )


def trial(args):
    args.output.mkdir(parents=True, exist_ok=True)
    all_modes = args.arms / "bbk-mode-all"
    control = args.arms / "bbk-mode-classic-control"
    for arm in (all_modes, control):
        if (arm / "source.txt").read_text(encoding="utf-8").strip() != args.source:
            raise ValueError(f"{arm.name} was built from a different revision")
    encoder = all_modes / "imitated.pt"
    fixtures = control / "dataset-fixtures.jsonl"
    with tempfile.TemporaryDirectory(prefix="bbk-head-trials-") as temporary:
        training = Path(temporary) / "teacher.jsonl"
        with training.open("w", encoding="utf-8") as output:
            subprocess.run(
                [str(args.trainer), "neural-training", "--mode-suite", "all",
                 "--games", str(args.training_games), "--seed", str(TRAINING_SEED)],
                stdout=output, check=True,
            )
        training_digest = sha256(training)
        fitted_models(args, encoder, training)
    subprocess.run(
        [sys.executable, str(NEURAL / "dataset_sessions.py"), "--fixtures", str(fixtures),
         "--checkpoint", str(encoder), "--seed", str(args.seed),
         "--output", str(args.output / "dataset.json")],
        check=True,
    )
    manifest = {
        "source": args.source,
        "seed": args.seed,
        "bbk_training_games": args.training_games,
        "bbk_training_sha256": training_digest,
        "bbk_pairs": args.pairs,
        "encoder_sha256": sha256(encoder),
        "fixtures_sha256": sha256(fixtures),
        "checkpoint_sha256": {head: sha256(args.output / f"{head}.pt") for head in HEADS},
    }
    (args.output / "trial.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    results = read_trial(args.output, args.source, args.seed)
    print_summary([results])


def require_shared(values, label):
    if any(value != values[0] for value in values[1:]):
        raise ValueError(f"architectures used different {label}")
    return values[0]


def read_trial(path, source, seed):
    manifest = read_json(path / "trial.json")
    if manifest["source"] != source or manifest["seed"] != seed:
        raise ValueError(f"{path.name} does not match the requested source and seed")
    fits = {head: read_json(path / f"{head}-fit.json") for head in HEADS}
    for head in HEADS:
        if (fits[head]["head"] != head or fits[head]["seed"] != seed
                or sha256(path / f"{head}.pt") != manifest["checkpoint_sha256"][head]):
            raise ValueError(f"{head} fit and checkpoint provenance differ")
    bbk_budget = require_shared([
        tuple(fit[key] for key in ("training_games", "training_decisions", "training_exposures", "optimizer_steps"))
        for fit in fits.values()
    ], "BBK training budgets")
    params = [fit["head_parameters"] for fit in fits.values()]
    if max(params) > 1.03 * min(params):
        raise ValueError("head parameter budgets differ by more than three percent")

    matches = {head: read_json(path / f"{head}-matches.json") for head in HEADS}
    for match in matches.values():
        pairs = manifest["bbk_pairs"]
        if (match["seed"] != MATCH_SEED or match["held_out_pairs"] != pairs
                or len(match["matches"]) != 2 * pairs or "planner_version" not in match):
            raise ValueError("BBK results do not match the held-out planner schedule")
    schedule = require_shared([paired_schedule(match) for match in matches.values()], "held-out starts")

    dataset = read_json(path / "dataset.json")
    if (dataset["seed"] != seed or dataset["fixtures_sha256"] != manifest["fixtures_sha256"]
            or dataset["checkpoint_sha256"] != manifest["encoder_sha256"]):
        raise ValueError("dataset benchmark used different fixtures or encoder")
    budget = dataset["budget_per_session"] * dataset["held_out_sessions"]
    if not all(dataset["policies"][head]["budgeted_steps"] == budget for head in HEADS):
        raise ValueError("dataset heads used different held-out decision budgets")
    challenges = dataset.get("held_out_challenges")
    if challenges:
        challenge_budget = dataset["budget_per_session"] * challenges["sessions"]
        if not all(row["budgeted_steps"] == challenge_budget for row in challenges["policies"].values()):
            raise ValueError("dataset heads used different challenge decision budgets")
    return {
        "manifest": manifest, "fits": fits, "matches": matches, "dataset": dataset,
        "bbk_budget": bbk_budget, "schedule": schedule,
    }


def print_summary(trials):
    manifest = trials[0]["manifest"]
    bbk_budget = trials[0]["bbk_budget"]
    dataset = trials[0]["dataset"]
    seeds = ", ".join(str(trial["manifest"]["seed"]) for trial in trials)
    print("## Dense, MoE, and hybrid decision heads\n")
    print(f"Source `{manifest['source']}`. Paired fit seeds {seeds}.")
    print(f"All BBK heads reused a frozen encoder fit across all three modes. Each fit used "
          f"{bbk_budget[1]:,} unique scored decisions, {bbk_budget[2]:,} scored exposures, "
          f"and {bbk_budget[3]:,} updates.\n")
    print(f"Each architecture faced the planner in {2 * manifest['bbk_pairs'] * len(trials)} games. "
          "Cells are wins/losses/draws/truncations. CPU latency summarizes the median of the per-seed p95s.\n")
    print("| Head | Parameters | Classic | Control | Discovery | Overall | Worker p95 (ms) |")
    print("| --- | ---: | ---: | ---: | ---: | ---: | ---: |")
    for head in HEADS:
        reports = [trial["matches"][head] for trial in trials]
        games = [game for report in reports for game in report["matches"]]
        by_mode = [win_cells(row for row in games if row["mode"] == mode)
                   for mode in ("classic", "control", "discovery")]
        p95 = statistics.median(report["inference"]["p95_round_trip_us"] for report in reports) / 1000
        print(f"| {head} | {trials[0]['fits'][head]['head_parameters']:,} | {' | '.join(by_mode)} "
              f"| {win_cells(games)} | {p95:.3f} |")

    print("\n### Multi-step dataset exploration\n")
    print(f"Each fit scored {dataset['training_decisions']:,} unique training decisions with "
          f"{dataset['optimizer_steps']:,} updates. Each policy replayed {dataset['held_out_sessions']} "
          f"held-out synthetic sessions per seed with {dataset['budget_per_session']} budgeted slots each. "
          "Opening another scope spends a step. Verified receipts determine finding credit.\n")
    print("| Head | Verified / slot | Verified / actual step | Findings after advance | Sessions with 2+ | Repeats | Blocked / unsupported | Model p95 (ms) |")
    print("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
    baselines = ("rule",) if "rule" in dataset["policies"] else ()
    for head in (*HEADS, *baselines):
        rows = [trial["dataset"]["policies"][head] for trial in trials]
        new = sum(row["verified_findings"] for row in rows)
        budgeted = sum(row["budgeted_steps"] for row in rows)
        actual = sum(row["actual_decisions"] for row in rows)
        after = sum(row["findings_after_scope_advance"] for row in rows)
        multi = sum(row["sessions_with_multiple_findings"] for row in rows)
        repeats = sum(row["duplicate_findings"] for row in rows)
        blocked = sum(row["blocked_proposals"] for row in rows)
        unsupported = sum(row["unsupported_executions"] for row in rows)
        p95 = "—" if head in baselines else f"{statistics.median(row['p95_cpu_ms'] for row in rows):.3f}"
        print(f"| {head} | {new / budgeted:.3f} | {new / actual:.3f} | {after} | {multi} | {repeats} "
              f"| {blocked} / {unsupported} | {p95} |")

    challenges = [trial["dataset"].get("held_out_challenges") for trial in trials]
    if all(challenges):
        first = challenges[0]
        print(f"\n### Held-out pattern challenges\n\nEach seed replayed {first['sessions']} sessions "
              f"covering {', '.join(first['patterns'])}. A completed analysis can yield no useful finding.\n")
        print("| Head | Verified / available | Decisions | Completed without useful finding | Unsupported |")
        print("| --- | ---: | ---: | ---: | ---: |")
        for head in (*HEADS, "rule"):
            reports = challenges[:1] if head == "rule" else challenges
            available = sum(report["available_verified_findings"] for report in reports)
            totals = [sum(report["policies"][head][key] for report in reports) for key in (
                "verified_findings", "actual_decisions", "completed_without_useful_findings", "unsupported_executions",
            )]
            print(f"| {head} | {totals[0]} / {available} | {totals[1]} | {totals[2]} | {totals[3]} |")

    print("\n| Seed | Dense BBK | MoE BBK | Hybrid BBK | Dense verified / slot | MoE verified / slot | Hybrid verified / slot |")
    print("| --- | ---: | ---: | ---: | ---: | ---: | ---: |")
    for trial in trials:
        games = " | ".join(win_cells(trial["matches"][head]["matches"]) for head in HEADS)
        findings = " | ".join(f"{trial['dataset']['policies'][head]['verified_per_budgeted_step']:.3f}" for head in HEADS)
        print(f"| {trial['manifest']['seed']} | {games} | {findings} |")
    print("\nThe dataset benchmark combines preverified synthetic scopes into sessions and fits each head "
          "on the same examples. Fit seeds replay the same held-out inputs. "
          "Dataset latency measures decision inference on common inputs with receipts already available.")


def summarize(args):
    trials = [read_trial(args.trials / f"bbk-head-seed-{seed}", args.source, seed) for seed in args.seeds]
    require_shared([
        tuple(trial["manifest"][key] for key in
              ("encoder_sha256", "bbk_training_sha256", "fixtures_sha256", "bbk_pairs"))
        for trial in trials
    ], "input provenance")
    require_shared([trial["bbk_budget"] for trial in trials], "BBK training budgets")
    require_shared([trial["schedule"] for trial in trials], "held-out starts")
    require_shared([
        tuple(trial["dataset"][key] for key in
              ("data_seed", "training_decisions", "optimizer_steps", "held_out_sessions", "budget_per_session"))
        for trial in trials
    ], "dataset decision budgets")
    require_shared([
        tuple(challenge.get(key) for key in ("patterns", "sessions", "available_verified_findings"))
        for trial in trials
        for challenge in [trial["dataset"].get("held_out_challenges") or {}]
    ], "held-out challenge scopes and budgets")
    print_summary(trials)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    fit = commands.add_parser("trial", help="run one paired fit seed")
    fit.add_argument("--trainer", required=True, type=Path)
    fit.add_argument("--arms", required=True, type=Path)
    fit.add_argument("--output", required=True, type=Path)
    fit.add_argument("--source", required=True)
    fit.add_argument("--seed", required=True, type=int)
    fit.add_argument("--training-games", type=int, default=96)
    fit.add_argument("--epochs", type=int, default=8)
    fit.add_argument("--pairs", type=int, default=72)
    aggregate = commands.add_parser("summary", help="validate and summarize paired CI trials")
    aggregate.add_argument("--trials", required=True, type=Path)
    aggregate.add_argument("--source", required=True)
    aggregate.add_argument("--seeds", nargs="+", type=int, default=SEEDS)
    args = parser.parse_args()
    if args.command == "trial":
        trial(args)
    else:
        summarize(args)


if __name__ == "__main__":
    main()
