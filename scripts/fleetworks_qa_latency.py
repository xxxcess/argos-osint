#!/usr/bin/env python3
"""Compare two packaged workstation benchmark reports collected on the same host."""

import argparse
from decimal import Decimal
import hashlib
import json
import math
from pathlib import Path

import fleetworks_workstation_bench as bench


METRICS = ("first_answer_text_ms", "terminal_ms")
BASELINE_LIMIT_PERCENT = 110
ARTIFACT_FIELDS = ("app_revision", "companion_sha256", "pack_manifest_sha256")


def latency_samples(report):
    if not isinstance(report, dict):
        raise ValueError("expected a workstation benchmark report object")
    revision, companion, pack = (report.get(field) for field in ARTIFACT_FIELDS)
    if (report.get("app_dirty") is not False or not isinstance(revision, str)
            or len(revision) != 40 or any(char not in "0123456789abcdef" for char in revision)
            or not bench.pack.is_digest(companion) or not bench.pack.is_digest(pack)):
        raise ValueError("expected a clean release revision and verified companion and pack digests")

    profile = report.get("inference_profile")
    writing_budget = report.get("writing_output_max_tokens")
    if (not isinstance(profile, dict) or profile.keys() != bench.qa.DEFAULT_INFERENCE_PROFILE.keys()
            or type(writing_budget) is not int or writing_budget <= 0):
        raise ValueError("expected complete inference profile and output budgets")
    bench.qa.checked_inference_profile(profile)

    rows = report.get("cases")
    if not isinstance(rows, list) or not rows or len(rows) % len(bench.CASES):
        raise ValueError("expected complete benchmark iterations")
    iteration_count = len(rows) // len(bench.CASES)
    runs = report.get("iterations", [report])
    if (not isinstance(runs, list) or len(runs) != iteration_count
            or any(not isinstance(run, dict) or run.get("initial_shutdown") != "checkpointed"
                   or run.get("restart_shutdown") != "checkpointed"
                   or run.get("paused_job_thread_survived_restart") is not True for run in runs)):
        raise ValueError("expected completed benchmark runs with restart verification")

    samples = {metric: [] for metric in METRICS}
    for index, row in enumerate(rows):
        iteration, case_index = divmod(index, len(bench.CASES))
        case = bench.CASES[case_index]
        if (not isinstance(row, dict) or type(row.get("iteration")) is not int or row["iteration"] != iteration + 1
                or (row.get("case"), row.get("question"), row.get("subject")) != case):
            raise ValueError(f"unexpected workload at row {index + 1}")
        if (row.get("route") != "generated_reply" or row.get("state") != "answered"
                or row.get("effective_model") != bench.pack.DEFAULT_CHAT_MODEL
                or row.get("checks_passed") is not True or row.get("route_passed") is not True
                or row.get("errors") != [] or row.get("style_issues") != []):
            raise ValueError(f"expected a successful generated answer at row {index + 1}")
        for stage, budget in (("thinking", profile["trace_max"]), ("writing", writing_budget)):
            tokens = row.get(f"{stage}_output_tokens")
            if type(tokens) is not int or not 0 < tokens <= budget:
                raise ValueError(f"invalid {stage} output token count at row {index + 1}")
        first, terminal = (row.get(metric) for metric in METRICS)
        if (type(first) not in (int, float) or type(terminal) not in (int, float)
                or not 0 <= first <= terminal < math.inf or terminal == 0):
            raise ValueError(f"invalid latency samples at row {index + 1}")
        samples[METRICS[0]].append(first)
        samples[METRICS[1]].append(terminal)
    return samples


def compare_reports(baseline, candidate):
    old_samples = latency_samples(baseline)
    new_samples = latency_samples(candidate)
    target, host, warmup = (baseline.get(field) for field in ("target", "host", "warmup_turns"))
    if (not isinstance(target, str) or target not in bench.native_platform.NATIVE_TARGETS
            or not isinstance(host, dict) or not all(isinstance(host.get(field), str) and host[field]
                                                     for field in ("system", "release", "arch"))
            or type(warmup) is not int or not 0 <= warmup <= bench.MAX_WARMUP_TURNS):
        raise ValueError("expected a supported target, host metadata and warmup count")
    for field in ("target", "host", "warmup_turns", "inference_profile", "writing_output_max_tokens"):
        candidate_value = candidate.get(field)
        if type(candidate_value) is not type(baseline[field]) or baseline[field] != candidate_value:
            raise ValueError(f"baseline and candidate differ in {field}")
    case_count = len(old_samples[METRICS[0]])
    if case_count != len(new_samples[METRICS[0]]):
        raise ValueError("baseline and candidate differ in measured iteration count")

    metrics = {}
    for metric in METRICS:
        old_p95 = bench.p95(old_samples[metric])
        new_p95 = bench.p95(new_samples[metric])
        metrics[metric] = {
            "baseline_p95": old_p95, "candidate_p95": new_p95,
            "passed": Decimal(str(new_p95)) * 100 <= Decimal(str(old_p95)) * BASELINE_LIMIT_PERCENT,
        }
    return {
        "scope": "packaged Embedded IPC",
        "target": target, "host": host, "warmup_turns": warmup, "cases_per_report": case_count,
        "inference_profile": baseline["inference_profile"],
        "writing_output_max_tokens": baseline["writing_output_max_tokens"],
        "baseline": {field: baseline[field] for field in ARTIFACT_FIELDS},
        "candidate": {field: candidate[field] for field in ARTIFACT_FIELDS},
        "limit_percent_of_baseline": BASELINE_LIMIT_PERCENT,
        "metrics": metrics, "passed": all(result["passed"] for result in metrics.values()),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__, epilog=(
        "Use the same benchmark version, hardware and configuration for both runs. "
        "Both reports must include their resolved inference profile and output budgets. "
        "The comparison covers IPC answer latency. Capture visible response and cancellation separately."
    ))
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    args = parser.parse_args()
    try:
        baseline = args.baseline.read_bytes()
        candidate = args.candidate.read_bytes()
        result = compare_reports(json.loads(baseline), json.loads(candidate))
    except (OSError, ValueError) as error:
        parser.error(str(error))
    result["baseline"]["report_sha256"] = hashlib.sha256(baseline).hexdigest()
    result["candidate"]["report_sha256"] = hashlib.sha256(candidate).hexdigest()
    print(json.dumps(result, indent=2))
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
