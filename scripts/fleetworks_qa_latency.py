#!/usr/bin/env python3
"""Compare packaged workstation benchmark reports collected on the same host."""

import argparse
from decimal import Decimal
import hashlib
import json
import math
import os
from pathlib import Path

import fleetworks_workstation_bench as bench


METRICS = ("first_answer_text_ms", "terminal_ms")
BASELINE_LIMIT_PERCENT = 110
QUALIFICATION_PAIRS = 5
MIN_QUALIFICATION_SAMPLES = 100
ARTIFACT_FIELDS = ("app_revision", "companion_sha256", "pack_manifest_sha256")
MATCH_FIELDS = ("target", "host", "warmup_turns", "inference_profile", "writing_output_max_tokens")
RUN_CONSTRAINTS = ("operator_memory_limit_mib", "worker_cpu_threads")
SUBMISSION_FIELDS = ("question", "starter", "source_kind", "thread_kind", "shortcut", "job_notification")


def report_measurements(report, *, qualification):
    if not isinstance(report, dict):
        raise ValueError("expected a workstation benchmark report object")
    revision, companion, pack = (report.get(field) for field in ARTIFACT_FIELDS)
    if (report.get("app_dirty") is not False or not isinstance(revision, str)
            or len(revision) != 40 or any(char not in "0123456789abcdef" for char in revision)
            or not bench.pack.is_digest(companion) or not bench.pack.is_digest(pack)):
        raise ValueError("expected a clean release revision and verified companion and pack digests")
    target, host, warmup = (report.get(field) for field in MATCH_FIELDS[:3])
    if (not isinstance(target, str) or target not in bench.native_platform.NATIVE_TARGETS
            or not isinstance(host, dict) or not all(isinstance(host.get(field), str) and host[field]
                                                     for field in ("system", "release", "arch"))
            or type(warmup) is not int or not 0 <= warmup <= bench.MAX_WARMUP_TURNS):
        raise ValueError("expected a supported target, host metadata and warmup count")
    if qualification and warmup != 1:
        raise ValueError("qualification reports require one warmup turn per run")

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
    if qualification and iteration_count != 1:
        raise ValueError("qualification requires each report to contain one measured run")
    if iteration_count == 1 and "iterations" in report:
        raise ValueError("expected single-run evidence at the top level of the report")
    runs = [report] if iteration_count == 1 else report.get("iterations")
    if (not isinstance(runs, list) or len(runs) != iteration_count
            or any(not isinstance(run, dict) or run.get("initial_shutdown") != "checkpointed"
                   or run.get("restart_shutdown") != "checkpointed"
                   or run.get("paused_job_thread_survived_restart") is not True for run in runs)):
        raise ValueError("expected completed benchmark runs with restart verification")

    constraints = []
    for run in runs:
        transport, generator = run.get("transport"), run.get("generator")
        if (not isinstance(transport, dict) or transport.get("transport") != "embedded-unix-socket"
                or transport.get("socket_family") != "unix" or transport.get("socket_type") != "stream"
                or not isinstance(generator, dict) or generator.get("effective") != bench.pack.DEFAULT_CHAT_MODEL):
            raise ValueError("expected packaged Embedded transport and generator evidence")
        seen = {field: run[field] for field in RUN_CONSTRAINTS if field in run}
        if any(type(value) is not int or value <= 0 for value in seen.values()):
            raise ValueError("invalid reported memory or worker thread constraint")
        if qualification and ("operator_memory_limit_mib" not in seen
                              or type(run.get("warmup_completed")) is not int or run["warmup_completed"] != 1):
            raise ValueError("qualification requires a recorded memory limit and one successful warmup")
        constraints.append(seen)

    samples = {metric: [] for metric in METRICS}
    workload = []
    for index, row in enumerate(rows):
        iteration, case_index = divmod(index, len(bench.CASES))
        case = bench.CASES[case_index]
        if (not isinstance(row, dict) or type(row.get("iteration")) is not int or row["iteration"] != iteration + 1
                or (row.get("case"), row.get("question"), row.get("subject")) != case):
            raise ValueError(f"unexpected workload at row {index + 1}")
        if (row.get("route") != "generated_reply" or row.get("expected_route") != "generated_reply"
                or row.get("state") != "answered" or row.get("admitted_to_worker") is not True
                or row.get("effective_model") != bench.pack.DEFAULT_CHAT_MODEL
                or row.get("checks_passed") is not True or row.get("route_passed") is not True
                or row.get("errors") != [] or row.get("style_issues") != []):
            raise ValueError(f"expected a successful generated answer at row {index + 1}")
        submission = row.get("submission")
        if qualification or "submission" in row:
            if (not isinstance(submission, dict) or submission.keys() != set(SUBMISSION_FIELDS)
                    or not isinstance(submission["question"], str) or not submission["question"].strip()
                    or any(submission[field] is not None and not isinstance(submission[field], str)
                           for field in ("starter", "source_kind", "thread_kind"))
                    or any(type(submission[field]) is not bool for field in ("shortcut", "job_notification"))):
                raise ValueError(f"expected actual submitted workload at row {index + 1}")
        workload.append(submission)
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
    return samples, workload, constraints


def compare_reports(baseline, candidate):
    return compare_report_pairs([(baseline, candidate)], qualification=False)


def compare_report_pairs(pairs, *, qualification):
    expected_pairs = QUALIFICATION_PAIRS if qualification else 1
    if len(pairs) != expected_pairs:
        raise ValueError(f"expected {expected_pairs} baseline/candidate report pairs")
    baseline, candidate = pairs[0]
    old_samples, reference_workload, reference_constraints = report_measurements(baseline, qualification=qualification)
    case_count = len(reference_workload)
    new_samples = {metric: [] for metric in METRICS}
    for index, pair in enumerate(pairs):
        for side, (report, reference, pooled) in enumerate(zip(pair, pairs[0], (old_samples, new_samples))):
            if index == 0 and side == 0:
                continue
            samples, workload, constraints = report_measurements(report, qualification=qualification)
            for field in MATCH_FIELDS:
                if baseline[field] != report[field]:
                    raise ValueError(f"reports differ in {field}")
            if len(workload) != case_count:
                raise ValueError("reports differ in measured iteration count")
            if workload != reference_workload:
                raise ValueError("reports differ in actual submitted workload")
            if constraints != reference_constraints:
                raise ValueError("reports differ in their reported memory or worker thread constraints")
            if any(report[field] != reference[field] for field in ARTIFACT_FIELDS):
                raise ValueError("a report changes the frozen artifacts on its side of the comparison")
            for metric in METRICS:
                pooled[metric].extend(samples[metric])
    sample_count = len(old_samples[METRICS[0]])
    if qualification and sample_count < MIN_QUALIFICATION_SAMPLES:
        raise ValueError(f"qualification requires at least {MIN_QUALIFICATION_SAMPLES} samples per side")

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
        "protocol": "five_pair" if qualification else "development_only",
        **{field: baseline[field] for field in MATCH_FIELDS},
        "cases_per_report": case_count, "samples_per_side": sample_count,
        "run_constraints": reference_constraints,
        "baseline": {field: baseline[field] for field in ARTIFACT_FIELDS},
        "candidate": {field: candidate[field] for field in ARTIFACT_FIELDS},
        "limit_percent_of_baseline": BASELINE_LIMIT_PERCENT,
        "metrics": metrics, "passed": all(result["passed"] for result in metrics.values()),
    }


def unique_json_fields(pairs):
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ValueError("duplicate JSON field in benchmark report")
    return fields


def load_report_pairs(paths):
    identities, contents = set(), set()
    pairs, hashes = [], []
    for pair in paths:
        reports, digests = [], []
        for path in pair:
            with path.open("rb") as source:
                stat = os.fstat(source.fileno())
                identity = (stat.st_dev, stat.st_ino)
                if identity in identities:
                    raise ValueError(f"duplicate benchmark report file: {path}")
                identities.add(identity)
                raw = source.read()
            report = json.loads(raw, object_pairs_hook=unique_json_fields)
            canonical = json.dumps(report, sort_keys=True, separators=(",", ":"), allow_nan=False)
            content_digest = hashlib.sha256(canonical.encode()).digest()
            if content_digest in contents:
                raise ValueError(f"duplicate benchmark report content: {path}")
            contents.add(content_digest)
            reports.append(report)
            digests.append(hashlib.sha256(raw).hexdigest())
        pairs.append(reports)
        hashes.append(dict(zip(("baseline_sha256", "candidate_sha256"), digests)))
    return pairs, hashes


def main():
    parser = argparse.ArgumentParser(description=__doc__, epilog=(
        "For qualification, collect baseline and candidate in alternating order and provide five --pair arguments. "
        "The reports cannot verify collection order. Use the same benchmark version, hardware and configuration. "
        "The comparison covers IPC answer latency. Capture visible response and cancellation separately."
    ))
    parser.add_argument("reports", nargs="*", type=Path, metavar="REPORT",
                        help="development-only baseline and candidate report")
    parser.add_argument("--pair", nargs=2, action="append", type=Path, metavar=("BASELINE", "CANDIDATE"),
                        help="one ordered report pair, repeated five times for the qualification protocol")
    args = parser.parse_args()
    if (args.pair and args.reports) or (not args.pair and len(args.reports) != 2):
        parser.error("provide one positional development pair or five --pair arguments")
    qualification = args.pair is not None
    if qualification and len(args.pair) != QUALIFICATION_PAIRS:
        parser.error(f"expected {QUALIFICATION_PAIRS} --pair arguments")
    try:
        pairs, hashes = load_report_pairs(args.pair or [args.reports])
        result = compare_report_pairs(pairs, qualification=qualification)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    if qualification:
        result["report_pairs"] = hashes
    else:
        result["baseline"]["report_sha256"] = hashes[0]["baseline_sha256"]
        result["candidate"]["report_sha256"] = hashes[0]["candidate_sha256"]
    print(json.dumps(result, indent=2))
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
