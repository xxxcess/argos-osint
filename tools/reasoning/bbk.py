"""Run matched, seat-swapped simulations and independent hidden-target searches."""

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from engine import ARMS

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
NEURAL = ROOT / "tools/bbk-trainer/neural"
sys.path.insert(0, str(NEURAL))
import discovery_v2_moe as search
from learning_benchmark import paired_schedule

POLICIES = (*ARMS, "flat", "reforward")
SEED = 782619
BUDGET = 120


def play(args, mode, arm):
    raw = args.output / f"bbk-{mode}-{arm}.json"
    stats = raw.with_suffix(".stats.json")
    cmd = [str(ROOT / "target/agents/release/bbk-trainer")]
    worker = NEURAL / "runner.py" if arm == "current" else HERE / "bbk_worker.py"
    if mode == "search":
        cmd.extend(
            [
                "discovery-v2-benchmark",
                "--games",
                str(args.games),
                "--budget",
                str(BUDGET),
            ]
        )
    else:
        cmd.extend(
            [
                "benchmark-neural",
                "--mode-suite",
                "all",
                "--squads",
                "--pairs",
                str(args.pairs),
            ]
        )
        if mode == "duel":
            cmd.extend(["--opponent-checkpoint", str(args.output / "opponent.pt")])
    cmd.extend(
        [
            "--seed",
            str(args.seed),
            "--variant",
            search.VARIANT,
            "--python",
            sys.executable,
            "--checkpoint",
            str(args.checkpoint),
            "--worker",
            str(worker),
        ]
    )
    env = dict(
        os.environ,
        REASONING_ARM=arm,
        REASONING_V2=str(int(mode == "search")),
        REASONING_STATS=str(stats),
        PYTHONDONTWRITEBYTECODE="1",
    )
    output = subprocess.check_output(cmd, env=env, timeout=1000)
    report = json.loads(output)
    if mode == "search":
        search.validate_benchmark(
            report, seed=args.seed, games=args.games, budget=BUDGET
        )
    else:
        if len(paired_schedule(report)) != args.pairs:
            raise ValueError("incomplete seat pairs")
    raw.write_bytes(output)
    print(mode, arm, report.get("by_mode", "OK"), flush=True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("checkpoint", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--pairs", type=int, default=72)
    parser.add_argument("--games", type=int, default=64)
    parser.add_argument("--jobs", type=int, default=3)
    parser.add_argument("--seed", type=int, default=SEED)
    parser.add_argument(
        "--confirm",
        action="store_true",
        help="Confirm with current, native and hybrid only",
    )
    args = parser.parse_args()
    if args.checkpoint.name == "opponent.pt":
        parser.error("opponent.pt is reserved for the matched baseline")
    if args.confirm and args.seed == SEED:
        parser.error("supply a new confirmation seed")
    args.output.mkdir(parents=True, exist_ok=False)
    digest = hashlib.sha256(args.checkpoint.read_bytes()).hexdigest()
    shutil.copyfile(args.checkpoint, args.output / "opponent.pt")
    policies = ("current", "native", "hybrid") if args.confirm else POLICIES
    jobs = [(m, a) for a in policies for m in ("match", "search")] + [
        ("duel", "hybrid")
    ]
    with ThreadPoolExecutor(args.jobs) as pool:
        list(pool.map(lambda pair: play(args, *pair), jobs))
    if digest != hashlib.sha256(args.checkpoint.read_bytes()).hexdigest():
        raise ValueError("checkpoint drift")
    (args.output / "checkpoint.sha256").write_text(digest + "\n")


if __name__ == "__main__":
    main()
