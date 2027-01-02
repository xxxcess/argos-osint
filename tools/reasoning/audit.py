"""Check pairing, provenance and controls, then summarize the offline comparisons."""

import argparse
import gzip
import hashlib
import json
from pathlib import Path
from statistics import mean

import numpy as np
from bbk import BUDGET, POLICIES, paired_schedule, search


def read(path):
    return json.loads(path.read_text())


def require(check, message):
    if not check:
        raise ValueError(message)


def intervals(values):
    x = np.asarray(values)
    means = np.random.default_rng(93362).choice(x, (5000, len(x))).mean(axis=1)
    return [round(float(i), 5) for i in (x.mean(), *np.quantile(means, [0.025, 0.975]))]


def pair_delta(a, b):
    # One resampling unit per starting board, including both seats.
    return intervals((np.asarray(a) - np.asarray(b)).reshape((-1, 2)).mean(axis=1))


def tournament(folder, primary):
    policies = POLICIES if primary else ("current", "native", "hybrid")
    matches = {arm: read(folder / f"bbk-match-{arm}.json") for arm in policies}
    matches["duel"] = read(folder / "bbk-duel-hybrid.json")
    schedule = paired_schedule(matches["current"])
    seed = matches["current"]["seed"]
    for m in matches.values():
        require(m["seed"] == seed and paired_schedule(m) == schedule, "unpaired starts")
        require(all(row["truncated"] == 0 for row in m["by_mode"]), "truncated match")
        require(
            m["classic_replay"]["replay_divergences"]
            == m["classic_replay"]["visibility_divergences"]
            == 0,
            "BBK replay mismatch",
        )
    if primary:
        require(
            matches["native"]["matches"] == matches["written"]["matches"],
            "native/written match mismatch",
        )

    def points(arm, mode):
        return [
            int(r["result"] == "gnn_win") + 0.5 * (r["result"] == "draw")
            for r in matches[arm]["matches"]
            if r["mode"] == mode
        ]

    modes = {}
    for mode in ("classic", "control", "discovery"):
        scores = {arm: points(arm, mode) for arm in matches}
        modes[mode] = {
            "wdl": {
                arm: [s.count(1), s.count(0.5), s.count(0)] for arm, s in scores.items()
            },
            "points_delta_vs_current": {
                a: pair_delta(scores[a], scores["current"])
                for a in ("hybrid", "native")
            },
            "duel_margin": pair_delta(scores["duel"], [1 - p for p in scores["duel"]]),
        }
    episodes = {}
    for arm in policies:
        s = read(folder / f"bbk-search-{arm}.json")
        search.validate_benchmark(
            s, seed=seed, games=s["episodes_per_policy"], budget=BUDGET
        )
        for p in s["policies"]:
            name = arm if p["policy"] == "neural" else p["policy"]
            if name in episodes:
                require(episodes[name] == p["episodes"], "control mismatch")
            episodes[name] = p["episodes"]
    if primary:
        require(
            episodes["native"] == episodes["written"], "native/written search mismatch"
        )

    def keys(rows):
        return [
            (r["scenario_seed"], r["family"], r["target_count"], r["traversable_cells"])
            for r in rows
        ]

    require(
        all(keys(rows) == keys(episodes["current"]) for rows in episodes.values()),
        "map drift",
    )
    search_results = {}
    for arm, rows in episodes.items():
        search_results[arm] = {
            "targets": sum(r["target_count"] for r in rows),
            "found": [
                sum(t <= k for r in rows for t in r["detection_steps"])
                for k in (12, 24, 60, 120)
            ],
            "mean_actions": round(mean(r["actions"] for r in rows), 2),
            "full_recovery": sum(r["discovered"] == r["target_count"] for r in rows),
            "delta_vs_current": intervals(
                [
                    (a["discovered"] - b["discovered"]) / a["target_count"]
                    for a, b in zip(rows, episodes["current"], strict=True)
                ]
            ),
        }
    return {
        "seed": seed,
        "pairs": len(schedule),
        "modes": modes,
        "search": search_results,
        "p95_us": {a: r["inference"]["p95_round_trip_us"] for a, r in matches.items()},
    }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("base", type=Path)
    root = parser.parse_args().base
    digest = read(root / "fit.json")["sha256"]
    result = {}
    for folder in ("bbk", "confirm"):
        require(
            (root / folder / "checkpoint.sha256").read_text().strip() == digest,
            "checkpoint drift",
        )
        result[folder] = tournament(root / folder, folder == "bbk")
    labs = read(root / "labs.json")
    require(labs["training"]["base_sha256"] == digest, "labs source")
    equal = read(root / "equal-work.json")
    require(
        equal["sha256"]
        == labs["training"]["fitted_sha256"]
        == read(root / "reforward-labs.json")["sha256"],
        "semantic fit drift",
    )
    traces = root / "labs.streams.jsonl.gz"
    require(
        hashlib.sha256(traces.read_bytes()).hexdigest() == labs["trace_sha256"],
        "trace drift",
    )
    with gzip.open(traces, "rt") as handle:
        result["pages"] = sum(len(json.loads(line)["pages"]) for line in handle)
    for domain in ("kingdoms", "infil"):
        arms = equal[domain]
        current = np.array(arms["current"]["hits"])
        require(
            all(
                a["work"] == 3 * len(current) and len(a["hits"]) == len(current)
                for a in arms.values()
            ),
            "unequal budget",
        )
        result[domain] = {
            "steps": 3 * len(current),
            "hits": {k: sum(v["hits"]) for k, v in arms.items()},
            "paired_delta": {
                k: intervals(np.array(arms["hybrid"]["hits"]) - arms[k]["hits"])
                for k in ("current", "hybrid_flat")
            },
        }
    studio = read(root / "studio.json")
    for name in ("studio", "studio-second", "studio-third"):
        require(
            hashlib.sha256((root / f"{name}.jsonl").read_bytes()).hexdigest()
            == studio["receipts_sha256"],
            "studio replay drift",
        )
    result["studio_replay_digest"] = studio["receipts_sha256"]
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
