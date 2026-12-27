"""Offline paired Kingdoms and Infil streams using the repository semantic MoE."""

import argparse
import gzip
import json
import sys
import time
from dataclasses import replace
from pathlib import Path

import torch
from engine import ARMS, choose

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bbk-trainer" / "neural"))
import two_labs_benchmark as labs
from controlled_rank_protocol import assert_disjoint, utility

POLICIES = (*ARMS, "hybrid_flat")
LENGTHS = (1, 2, 5, 10)


def train(checkpoint, output):
    """Follow two_labs_benchmark.fit with its semantic head and frozen encoder."""
    model = labs.load_checkpoint(checkpoint, labs.COMBINED_VARIANT).eval()
    if model.head != "hybrid":
        raise ValueError("expected a hybrid BBK MoE checkpoint")
    model.requires_grad_(False)
    frozen = {
        k: v.clone()
        for k, v in model.state_dict().items()
        if not k.startswith("scorer.")
    }
    model.scorer.requires_grad_(True)
    scenarios = [
        s
        for d in labs.DOMAINS
        for s in labs.generate_scenarios(
            d, "train", labs.TRAIN_PER_FAMILY, labs.TRAIN_SEED
        )
    ]
    fit = labs.fit(model, labs.demonstrations(scenarios), mode=1)
    if any(not torch.equal(v, model.state_dict()[k]) for k, v in frozen.items()):
        raise ValueError("Two-Labs changed a frozen tensor")
    labs.save_checkpoint(model, output, labs.COMBINED_VARIANT)
    return model.requires_grad_(False), {
        "recipe": "two_labs_benchmark.semantic_trained_moe",
        "train_episodes": len(scenarios),
        "seed": labs.TRAIN_SEED,
        "fit_seed": labs.FIT_SEED,
        "optimizer_steps": fit["optimizer_steps"],
        "trainable_parameters": fit["trainable_parameters"],
        "base_sha256": labs.sha256(checkpoint),
        "fitted_sha256": labs.sha256(output),
    }


def routing(candidates, cue_score, *, support):
    """Reuse the adaptive control's public cue weights and 0.54 threshold.

    WAIT takes precedence over STOP when arrivals remain. No propagation
    between these control actions and the observed probes.
    """
    pending = any(c.action_id == labs.WAIT for c in candidates)
    facts, edges = [], []
    for i, c in enumerate(candidates):
        if c.action_id == labs.STOP:
            facts.append(0.53 if pending else 0.54)
        elif c.action_id == labs.WAIT:
            facts.append(0.54)
        else:
            facts.append(cue_score(c, adaptive=True))
            edges.extend(
                (i, j)
                for j, other in enumerate(candidates)
                if j != i
                and other.group >= 0
                and (other.group == c.group or other.kind == c.kind)
            )
    if support:
        # The public features are hits/(n+1), misses/(n+1) from earlier
        # probes only. Convert to (hits+1)/(n+2) for a smoothed group node.
        groups = {}
        for i, c in enumerate(candidates):
            good, bad = c.features[9:11]
            if c.group < 0 or good + bad == 0:
                continue
            if c.group not in groups:
                groups[c.group] = len(facts)
                facts.append((1 - bad) / (2 - good - bad))
            edges.append((i, groups[c.group]))
    return facts, edges


@torch.inference_mode()
def play(scenario, arm, model, state, *, fixed_steps=None):
    episode = scenario.new_episode()
    latency, wall, history = [], [], []
    reranked = 0
    while not episode.done:
        candidates = episode.observe()
        if fixed_steps is not None and (
            len(history) >= fixed_steps or len(candidates) == 1
        ):
            episode.step(labs.STOP)
            break
        begin = time.perf_counter_ns()
        start = time.process_time_ns()
        if arm in ("native", "written"):
            scores = [0.0] * len(candidates)
        else:
            frame = labs.observation_frame(candidates, history, semantic=True)
            batch = labs.Frame(*(x.unsqueeze(0) for x in frame))
            logits, state = model(batch, 1, state)
            scores = logits[0, : len(candidates)].tolist()
        if arm == "current":
            facts, edges = [0.0] * len(candidates), []
        else:
            facts, edges = routing(
                candidates, episode._cue_score, support=arm != "repeat"
            )
            # Inert logits keep the model range unchanged. Support nodes
            # can send messages but they can never become actions.
            scores.extend([min(scores)] * (len(facts) - len(scores)))
        selectable = len(candidates)
        if fixed_steps is not None:
            if candidates[-1].action_id != labs.STOP:
                raise ValueError("expected final STOP")
            selectable -= 1
        # Same hybrid blend, support nodes and normalization, no edges.
        if arm == "hybrid_flat":
            selected = choose("hybrid", scores, facts, [], count=selectable)
        else:
            selected = choose(arm, scores, facts, edges, count=selectable)
        latency.append((time.process_time_ns() - start) / 1e6)
        wall.append((time.perf_counter_ns() - begin) / 1e6)
        if not 0 <= selected < selectable:
            raise ValueError("invalid decision")
        initial = facts if arm in ("native", "written") else scores
        reranked += int(selected != max(range(selectable), key=initial.__getitem__))
        action = candidates[selected].action_id
        receipt = episode.step(action)
        history.append((action, receipt.hit))
    return {
        **episode.metrics(),
        "decisions": history,
        "decision_cpu_ms": latency,
        "reranked": reranked,
        "decision_wall_ms": wall,
        "scenario_id": scenario.scenario_id,
        "family": scenario.family,
    }, state


def report(streams, length):
    """Resample paired streams, keeping dependent pages together."""
    totals, pairs, summary = {}, {}, {}
    for arm, runs in streams.items():
        rows = [row for run in runs for row in run[:length]]
        summary[arm] = labs.summary(rows)
        summary[arm]["reranked"] = sum(r["reranked"] for r in rows)
        summary[arm]["decisions"] = sum(len(r["decisions"]) for r in rows)
        summary[arm]["utility_per_page"] = sum(map(utility, rows)) / len(rows)
        summary[arm]["p95_wall_ms"] = labs.p95(
            [t for r in rows for t in r["decision_wall_ms"]]
        )
        totals[arm] = [
            {
                "scenario_id": run[0]["scenario_id"],
                "hits": sum(r["hits"] for r in run[:length]),
            }
            for run in runs
        ]
    for arm in streams:
        if arm != "current":
            pairs[arm] = labs.paired(totals[arm], totals["current"])
    return {
        "arms": summary,
        "paired_hits_per_stream": pairs,
        "hybrid_minus_flat_hits_per_stream": labs.paired(
            totals["hybrid"], totals["hybrid_flat"]
        ),
    }


def evaluate(domain, model, per_family):
    # Page 1 uses the standard held-out seed. Subsequent pages retain the
    # domain/family and recurrent state but replace the public local shortlist.
    pages = [
        tuple(
            replace(s, scenario_id=f"{labs.TEST_SEED + page}/{s.scenario_id}")
            for s in labs.generate_scenarios(
                domain, "heldout", per_family, labs.TEST_SEED + page
            )
        )
        for page in range(max(LENGTHS))
    ]
    training = labs.generate_scenarios(
        domain, "train", labs.TRAIN_PER_FAMILY, labs.TRAIN_SEED
    )
    populations = assert_disjoint(training, *pages)
    streams = {arm: [] for arm in POLICIES}
    for i, scenarios in enumerate(zip(*pages, strict=True)):
        # Rotate the order so the same arm does not always get a cold cache.
        for arm in POLICIES[i % len(POLICIES) :] + POLICIES[: i % len(POLICIES)]:
            run, state = [], None
            for scenario in scenarios:
                row, state = play(scenario, arm, model, state)
                run.append(row)
            streams[arm].append(run)
        reference = labs.evaluate(scenarios[0], "semantic_trained_moe", model)
        actions = [(r["action"], r["hit"]) for r in reference["decisions"]]
        if actions != streams["current"][i][0]["decisions"]:
            raise ValueError("baseline differs from the repository evaluator")
        for a, b in zip(streams["native"][i], streams["written"][i], strict=True):
            if a["decisions"] != b["decisions"]:
                raise ValueError("native and written traces disagree")
    return {
        "streams_per_arm": len(pages[0]),
        "train_then_page_hashes": [pop["content_sha256"] for pop in populations],
        "page_prefixes": {length: report(streams, length) for length in LENGTHS},
    }, streams


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--checkpoint", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True, help="JSON path")
    parser.add_argument("--per-family", type=int, default=labs.TEST_PER_FAMILY)
    args = parser.parse_args()
    torch.set_num_threads(1)
    torch.manual_seed(labs.FIT_SEED)
    torch.use_deterministic_algorithms(True)
    paths = [
        args.output,
        args.output.with_suffix(".semantic.pt"),
        args.output.with_suffix(".streams.jsonl.gz"),
    ]
    if len({p.resolve() for p in paths}) != 3 or any(p.exists() for p in paths):
        raise ValueError("use fresh names for the report, model and traces")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    model, training = train(args.checkpoint, args.output.with_suffix(".semantic.pt"))
    result = {
        "training": training,
        "torch": torch.__version__,
        "page_seeds": [labs.TEST_SEED + i for i in range(max(LENGTHS))],
        "protocol": "Nested independent pages per family. Carry GRU/TCN, reset local IDs and receipts. STOP ends a page.",
    }
    traces = args.output.with_suffix(".streams.jsonl.gz")
    with gzip.open(traces, "wt", encoding="utf-8") as out:
        for domain in labs.DOMAINS:
            result[domain], streams = evaluate(domain, model, args.per_family)
            for arm, runs in streams.items():
                for run in runs:
                    out.write(
                        json.dumps(
                            {"domain": domain, "arm": arm, "pages": run},
                            allow_nan=False,
                        )
                        + "\n"
                    )
            print(
                domain, result[domain]["streams_per_arm"], "streams per arm", flush=True
            )
    if labs.sha256(args.checkpoint) != training["base_sha256"]:
        raise ValueError("base checkpoint changed")
    result["trace_sha256"] = labs.sha256(traces)
    args.output.write_text(
        json.dumps(result, allow_nan=False, indent=2) + "\n", encoding="utf-8"
    )


if __name__ == "__main__":
    main()
