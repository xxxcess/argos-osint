"""Run matched synthetic Vigil development comparisons without exporting weights."""

import argparse
import hashlib
import json
import math
import random
from collections import Counter
from pathlib import Path

# train configures single-threaded BLAS before importing NumPy.
from train import MODEL, build, calibrate, metrics, predict, serialized

import numpy as np

from network import fit, forward
from scenarios import ACTIONS, SEED, eligible, encode, record, retained_rows
from summary import SUMMARY_FEATURES, bounded_summary_features

FIT_SEEDS = (SEED, SEED + 1, SEED + 2, SEED + 3, SEED + 4)
COUNTS = (1, 2, 4, 8, 9, 16)
EPOCHS = 20
RELATIONAL = (
    "same_tool_host_requests_15s", "same_tool_host_requests_60s",
    "closest_same_tool_host_age", "mean_same_tool_host_interval",
    "matching_file_request_pairs_10m", "closest_matching_file_request_age",
    "same_tool_other_host_requests_10m", "retained_gaps",
)
CONTROL = (
    "all_rows_15s", "all_rows_60s", "closest_row_age", "mean_row_interval",
    "all_files_and_requests_10m", "closest_file_or_request_age",
    "all_requests_10m", "retained_gaps",
)
MECHANISMS = ("burst_retry", "multi_job_link")


def timings(rng, count):
    cadence = rng.randrange(5)
    if cadence == 3:
        # Backoff mixed with ordinary short retries, with a bounded horizon.
        intervals = [min(90_000, 1000 * 2**i) for i in range(count)]
    else:
        low, high = ((100, 800), (2000, 2000), (500, 13_000), (0, 0), (16_000, 45_000))[cadence]
        intervals = [rng.randint(low, high) for _ in range(count)]
    return np.cumsum(intervals).tolist()


def cross(example, index, generator_seed):
    """Vary history for matched cases without changing the focus or its oracle."""
    scenario = example["scenario"]
    if scenario not in ("retry", "request_after_file", "unrelated_host", "new_host"):
        return example
    events = [row.copy() for row in example["observations"]]
    focus = events.pop()
    rng = random.Random(f"{generator_seed}/{example['split']}/{index}")
    count = rng.choice(COUNTS)
    if scenario == "retry":
        # One original attempt already supports this label. Replace it with a
        # varying burst whose visible facts still support the same local check.
        events = [row for row in events if not (
            row["kind"] == "request" and row["host"] == focus["host"]
            and row["subject"] == focus["subject"]
        )]
    for i, age in enumerate(timings(rng, count)):
        host = focus["host"] if scenario == "retry" else (
            f"background-{i if rng.random() < .55 else 0}.invalid"
        )
        tool = focus["subject"] if scenario == "retry" or rng.random() < .75 else "other-job"
        events.append(record("request", tool, focus["at_ms"] - age, host=host,
                             app="Fleetworks", count=1))
    if scenario == "request_after_file":
        # Bring the same-host file into a variety of frames, including frames
        # crowded by unrelated requests. The check's ten-minute window holds.
        matching = next(row for row in events if row["kind"] == "file" and row["host"] == focus["host"])
        matching["at_ms"] = focus["at_ms"] - rng.choice((200, 7500, 14_900, 15_100, 32_000,
                                                         59_900, 60_100, 300_000, 599_900))
    events.sort(key=lambda row: row["at_ms"])
    events.append(focus)
    for arrival_id, row in enumerate(events, 1):
        row["id"] = arrival_id
    return dict(example, observations=events)


def scaled_count(count):
    return math.log2(1 + count) / math.log2(33)


def scaled_age(ages):
    return math.log2(1 + min(ages) / 1000) / 12 if ages else 0.


def scaled_spacing(ages):
    if len(ages) < 2:
        return 0.
    return scaled_age([(max(ages) - min(ages)) / (len(ages) - 1)])


def summaries(events, feature_set):
    if feature_set == "bounded_summary":
        return bounded_summary_features(events)
    focus = events[-1]
    # Without a host, no same-host, cross-kind or competing-host relation
    # can match. Keep counting gaps with the exact retention policy.
    if feature_set == "relational" and not focus["host"]:
        gaps = sum(row["kind"] == "gap" for _, _, row in retained_rows(events))
        return [0.] * (len(RELATIONAL) - 1) + [scaled_count(gaps)]
    rows = [(focus["at_ms"] - row["at_ms"], row) for _, _, row in retained_rows(events)]
    gaps = sum(row["kind"] == "gap" for _, row in rows)
    if feature_set == "capacity_control":
        ages = [age for age, _ in rows]
        cross_kind = [age for age, row in rows if row["kind"] in ("file", "request") and age <= 600_000]
        competing = sum(row["kind"] == "request" and age <= 600_000 for age, row in rows)
    else:
        host = focus["host"]
        same_tool = [(age, row) for age, row in rows if focus["kind"] == row["kind"] == "request"
                     and focus["subject"] == row["subject"] and row["host"]]
        ages = [age for age, row in same_tool if host and row["host"] == host]
        opposite = {"file": "request", "request": "file"}.get(focus["kind"])
        cross_kind = [age for age, row in rows if opposite == row["kind"] and host
                      and row["host"] == host and age <= 600_000]
        competing = sum(host and row["host"] != host and age <= 600_000 for age, row in same_tool) if host else 0
    return [scaled_count(sum(age <= 15_000 for age in ages)),
            scaled_count(sum(age <= 60_000 for age in ages)), scaled_age(ages),
            scaled_spacing(ages), scaled_count(len(cross_kind)), scaled_age(cross_kind),
            scaled_count(competing), scaled_count(gaps)]


def inputs(rows, base, feature_set):
    if feature_set == "existing":
        return base
    extra = len(RELATIONAL)
    result = np.zeros((*base.shape[:-1], base.shape[-1] + extra))
    result[..., :-extra] = base
    result[:, -1, 0, -extra:] = [summaries(row["observations"], feature_set) for row in rows]
    return result


def crossed(rows, base, mask, seed):
    crossed_rows = [cross(row, i, seed) for i, row in enumerate(rows)]
    if any(old["desired_action"] != new["desired_action"]
           or allowed.tolist() != eligible(new["observations"][-1])
           or old["observations"][-1]["kind"] != new["observations"][-1]["kind"]
           for old, new, allowed in zip(rows, crossed_rows, mask, strict=True)):
        raise ValueError("Crossing must preserve preferred actions, focus kinds, and eligibility masks")
    changed = Counter(new["scenario"] for old, new in zip(rows, crossed_rows, strict=True) if old is not new)
    digest = hashlib.sha256()
    for row in crossed_rows:
        digest.update(serialized(row).encode())
    return (np.stack([encode(row["observations"]) if row is not old else tensor
                      for row, old, tensor in zip(crossed_rows, rows, base, strict=True)]),
            crossed_rows, dict(changed=changed, sha256=digest.hexdigest()))


def evaluated(logits, masks, labels, rows, threshold):
    correct_predictions = predict(logits, masks, threshold)
    report = {}
    choices = masks.sum(axis=1) > 1
    scenario_names = np.array([row["scenario"] for row in rows])
    for name, group in (("multi_choice", choices), ("wait_only", ~choices),
                        *((name, scenario_names == name) for name in MECHANISMS)):
        local = metrics(correct_predictions[group], masks[group], labels[group])
        if local["total"]:
            values = np.where(masks[group], logits[group], -np.inf)
            positions = np.arange(len(values))
            desired = values[positions, labels[group]]
            order = np.argsort(-values, axis=1, kind="stable")
            ranks = np.argmax(order == labels[group, None], axis=1) + 1
            values[positions, labels[group]] = -np.inf
            local.update(top_two=int(np.sum(ranks <= 2)), mean_desired_rank=float(ranks.mean()))
            if name != "wait_only":
                local["mean_desired_margin"] = float(np.mean(desired - np.max(values, axis=1)))
        report[name] = local
    return report


def run(output, generator_seed, data_only, pooling_ablation):
    train_x, train_m, train_y, train_rows, train_info = build("train", None)
    cal_x, cal_m, cal_y, cal_rows, cal_info = build("calibration", None)
    crossed_x, crossed_train, crossed_train_info = crossed(train_rows, train_x, train_m, generator_seed)
    crossed_c, crossed_cal, crossed_cal_info = crossed(cal_rows, cal_x, cal_m, generator_seed)
    evaluation = {name: build(name, None) for name in ("development", "holdout")}
    artifact_bytes = (MODEL / "v1.json").read_bytes()
    artifact = json.loads(artifact_bytes)
    schema = "watch-development-e3-v1" if pooling_ablation else "watch-development-e2-v1"
    report = dict(schema=schema, intent="development_only",
                  generator_seed=generator_seed, fit_seeds=FIT_SEEDS, epochs=EPOCHS,
                  numpy=np.__version__, artifact_sha256=hashlib.sha256(artifact_bytes).hexdigest(),
                  partitions=dict(train=train_info, calibration=cal_info, crossed_train=crossed_train_info,
                                  crossed_calibration=crossed_cal_info,
                                  **{name: data[-1] for name, data in evaluation.items()}),
                  features=dict(relational=RELATIONAL, capacity_control=CONTROL,
                                bounded_summary=SUMMARY_FEATURES), arms={})
    frozen_weights = {name: np.array(value) for name, value in artifact["weights"].items()}
    report["frozen_baseline"] = {
        name: evaluated(forward(x, frozen_weights)[0], m, y, rows, artifact["threshold"])
        for name, (x, m, y, rows, _) in evaluation.items()
    }
    if report["frozen_baseline"]["holdout"]["multi_choice"]["exact"] != 1277:
        raise ValueError("Frozen v1 development replay changed")
    # Finish the original-feature data comparison before fitting feature arms.
    feature_sets = ("existing",) if data_only else ("existing", "relational", "capacity_control")
    distributions = (
        ("original", train_x, train_rows, cal_x, cal_rows),
        ("crossed", crossed_x, crossed_train, crossed_c, crossed_cal),
    )
    if pooling_ablation:
        arms = [("relational", distributions[-1], name) for name in ("sqrt_count", "mean_count")]
    else:
        arms = [(features, distribution, "sqrt")
                for features in feature_sets for distribution in distributions]
    for feature_set, (distribution, x, source, c, calibration), pooling in arms:
        dev_sets = {name: (inputs(rows, x, feature_set), m, y, rows)
                    for name, (x, m, y, rows, _) in evaluation.items()}
        fitting_inputs = inputs(source, x, feature_set)
        calibration_inputs = inputs(calibration, c, feature_set)
        name = f"{distribution}/{feature_set}" + (f"/{pooling}" if pooling_ablation else "")
        report["arms"][name] = []
        for fit_seed in FIT_SEEDS:
            weights = fit(fitting_inputs, train_m, train_y, fit_seed, epochs=EPOCHS, pooling=pooling)
            calibration_logits = forward(calibration_inputs, weights, pooling)[0]
            # Evaluate against the same fixed legacy development cases in
            # every cell. The legacy holdout and these cases are both open.
            threshold = calibrate(calibration_logits, cal_m, cal_y)
            entry = dict(seed=fit_seed, threshold=float(threshold),
                         parameters=sum(w.size for w in weights.values()),
                         **{split: evaluated(forward(tx, weights, pooling)[0], tm, ty, rows, threshold)
                            for split, (tx, tm, ty, rows) in dev_sets.items()})
            report["arms"][name].append(entry)
        print(f"Finished {name}", flush=True)
    with output.open("x", encoding="utf-8") as handle:
        handle.write(json.dumps(report, indent=2, sort_keys=True, allow_nan=False) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="Write to a new report path")
    parser.add_argument("--generator-seed", type=int, default=20261214)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--data-only", action="store_true", help="Compare only the original features")
    mode.add_argument("--pooling-ablation", action="store_true", help="Compare square-root and mean pooling with a count channel")
    args = parser.parse_args()
    run(args.output, args.generator_seed, args.data_only, args.pooling_ablation)
