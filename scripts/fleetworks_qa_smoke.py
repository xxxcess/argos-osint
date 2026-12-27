#!/usr/bin/env python3
"""Exercise the real Inbox QA pack through a packaged Embedded companion."""

import argparse
from contextlib import contextmanager, suppress
from datetime import datetime, timezone
import hashlib
import io
from itertools import islice
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import threading
import time

import fleetworks_local_backend_smoke as embedded
import fleetworks_qa_pack as pack

ROOT = Path(__file__).resolve().parents[1]
TERMINAL = {"answered", "insufficient_context", "canceled", "failed"}
SUMMARY_QUESTION = "What is the current workstation readiness?"
FINDING_QUESTION = "Does the catalog need seeding?"
GENERAL_THREAD = {"kind": "general"}
JOB_DETAILS_QUESTION = "How far along is it?"
JOB_NOTIFICATION_QUESTION = "What happened with this job?"
READINESS_NOTIFICATION_QUESTION = "What happened with this readiness check?"
SHORTCUT_REQUEST_ID_PREFIX = "goto-thread-"
NOTIFICATION_QUESTION = "What are my most important notifications?"
NOTIFICATION_GROUPS = [
    {"topic": {"readiness": "registration"}, "severity": "warning", "unread": 1, "total": 1},
    {"topic": "connection", "severity": "informational", "unread": 1, "total": 1},
]
NOTIFICATION_REPLY = "registration, warning (1 unread of 1). connection, informational (1 unread of 1)."
GPT2_POSITIONS = 1024
WRITING_OUTPUT_TOKENS = 128
THINKING_OUTPUT_TOKENS = 96
DEFAULT_INFERENCE_PROFILE = {
    "thinking_input_target": 512, "thinking_input_max": GPT2_POSITIONS - THINKING_OUTPUT_TOKENS,
    "writing_input_target": 512, "writing_input_max": GPT2_POSITIONS - WRITING_OUTPUT_TOKENS,
    "trace_target": 64, "trace_max": THINKING_OUTPUT_TOKENS,
}
FIXTURE_MODEL_MEMORY_MIB = 2048
# The attached-job fixture must still be running at its last General question, after the expiry probe and
# five scoped turns (about 25 s). 16_384 rows finished first on Linux x86_64 CI (runs 47482180254, 47476860831).
# shortcut: a larger fixture widens the margin, it does not hold the job; replace it with a seed pause hook
# in the companion if a faster runner outpaces this size again.
RUNNING_SEED_ROWS = 65_536
ANSI = re.compile(r"\x1b\[[0-9;]*m")
DIAGNOSTIC = re.compile(r'\b(qa_(?:warm|replica|queue|turn|settings)_stage)="?([a-z0-9_]{1,40})\b')
CONTEXT_DIAGNOSTIC = re.compile(r'\bcode="?(embedded_workstation_context_(?:path_)?unavailable)\b')
DIAGNOSTIC_DETAIL = re.compile(
    r'\b(qa_warm_reason|qa_warm_elapsed_ms|landlock_abi|sanitized_os_error|worker_exit_code|worker_signal'
    r'|writing_elapsed_ms|writing_budget_ms|evidence_age_at_writing_ms)'
    r'="?(Some\(-?\d{1,9}\)|-?\d{1,9}|abandoned|landlock_abi)(?=["\s,|]|$)'
)
FIXED_DIAGNOSTIC_DETAIL = re.compile(
    r'\b(worker_panic_source|worker_panic_line|worker_panic_cause|qa_settings_error)="?([a-z0-9_]{1,40})(?=["\s,|]|$)'
)
SAFE_REJECTION = {
    "Backend inference is off": "inference_off",
    "Backend inference has no ready worker": "no_ready_worker",
    "Backend inference is unavailable": "coordinator_unavailable",
    "Current backend health could not be verified": "fresh_health_unavailable",
    "Inbox inference is busy": "busy",
}
CATALOG_TIMEOUT_SECONDS = 43 * 60
CATALOG_STAGE_TIMEOUT_SECONDS = 4 * 60
CHECKPOINT_POLL_SECONDS = 10
INDEX_PROGRESS_POLL_SECONDS = 20
CATALOG_PROGRESS_MILESTONES = 6
CATALOG_ROWS = 94_987
ROCKSDB_OPTIONS = {
    "write_buffer_size": 8 * 1024 * 1024,
    "max_write_buffer_number": 2,
    "min_write_buffer_number_to_merge": 1,
    "max_background_jobs": 2,
    "max_subcompactions": 1,
}
ROCKSDB_BLOCK_CACHE_BYTES = 16 * 1024 * 1024
SMAPS_ROLLUP_FIELDS = {
    "Rss", "Pss_Anon", "Pss_File", "Pss_Shmem", "Private_Clean", "Private_Dirty",
    "Shared_Clean", "Shared_Dirty", "Anonymous", "Swap",
}
TERMINAL_JOB_STATES = {"completed", "failed", "cancelled", "canceled", "stopped", "skipped", "superseded"}
ACTIVE_JOB_STATES = {"queued", "running", "waiting", "reconciling", "retry_scheduled"}
SAFE_CATALOG_FAILURES = {
    "setup_worker_resource_pressure", "setup_dataset_resource_budget",
    "setup_worker_memory_pressure", "setup_worker_disk_pressure", "setup_worker_pressure_unavailable",
    "setup_worker_parser_headroom", "setup_worker_pressure_timeout",
    "setup_interrupted", "native_domain_operation_failed",
}
SAFE_INDEX_REASONS = {
    "index_building", "index_catching_up", "index_generation_mismatch", "index_ingest_paused",
    "index_not_built", "index_not_ready", "index_reader_visible", "index_rebuild_correction_required",
    "index_rebuild_interrupted", "index_recovery_required", "index_source_mismatch",
    "index_source_not_started", "index_status_unavailable",
}
SAFE_INDEX_STATES = {
    "degraded", "indexing", "not_applicable", "not_built", "not_ready", "paused", "ready", "running",
    "stale", "throttled", "unavailable", "unknown",
}
INDEX_EVENT = re.compile(r'\bcode="?embedded_actor_index_(batch_elapsed|pressure_transition|merge_planned)"?(?=$|[\s,])')
INDEX_BATCH_FIELD = re.compile(r'\b(prepare_ms|write_ms|ack_ms|mutations)=([0-9]{1,9})(?=$|[\s,])')
INDEX_PRESSURE_FIELD = re.compile(r'\b(resident_bytes|disk_free_bytes)=([0-9]{1,20})(?=$|[\s,])')
INDEX_PRESSURE_REASON = re.compile(r'\breason="?([a-z_]{1,40})"?(?=$|[\s,])')
INDEX_PRESSURE_PAUSED = re.compile(r'\bpaused=(true|false)(?=$|[\s,])')
INDEX_MERGE_FIELD = re.compile(r'\b(inputs|documents)=([0-9]{1,9})(?=$|[\s,])')
INDEX_BATCH_DURATIONS = ("prepare_ms", "write_ms", "ack_ms")
CATALOG_EVENT_MILESTONES = 12
INDEX_PRESSURE_REASONS = {
    "memory_high_water", "disk_high_water", "pressure_measurement_unavailable",
    "query_latency_high_water", "commit_latency_high_water", "latency_probe_due", "none",
}
SEED_EVENT = re.compile(r'\bcode="?embedded_(actor_seed_batch_elapsed|actor_seed_phase_elapsed|backend_shutdown_phase)"?(?=$|[\s,])')
SEED_BATCH_FIELD = re.compile(
    r'\b(capacity_wait_us|capacity_in_commit_us|commit_us|plan_us|canonical_write_us|alias_write_us|'
    r'derived_write_us|rows|checkpoint|transaction_retries)=([0-9]{1,20})(?=$|[\s,])'
)
SEED_PHASE_ELAPSED = re.compile(r'\belapsed_us=([0-9]{1,20})(?=$|[\s,])')
CATALOG_PHASE = re.compile(r'\bphase="?([a-z_]{1,40})"?(?=$|[\s,])')
SEED_PHASES = {"admission", "csv_spool_validation", "job_progress", "job_log", "final_progress"}
SHUTDOWN_PHASES = {
    "ipc_input_stopped", "ipc_uploads_stopped", "maintenance_stopped", "shutdown_ack_queued",
    "ipc_drained", "health_stopped", "qa_stopped", "context_released",
    "runtime_shutdown_started", "runtime_shutdown_finished",
}
ROCKSDB_SHUTDOWN_INFO = re.compile(
    r'(?:^|\s)INFO[ \t]+surrealdb::core::kvs::rocksdb:[ \t]+'
    r'(?:Waiting for in-flight compactions to drain \(timeout: ([0-9]{1,4})s\)|Cancelling background work)$'
)
SHUTDOWN_TASK_LIMIT = 64
SHUTDOWN_WAIT_CHANNELS = {
    "bit_wait_io", "do_epoll_wait", "do_wait", "ep_poll", "filemap_fdatawait_range",
    "folio_wait_bit_common", "futex_wait", "futex_wait_queue", "futex_wait_queue_me",
    "hrtimer_nanosleep", "io_schedule", "io_schedule_timeout", "pipe_read", "pipe_write",
    "poll_schedule_timeout", "schedule_timeout", "wait_for_completion", "wait_woken",
}


def require(condition, description):
    if not condition:
        raise ValueError(description)


def authorize(registration):
    return {
        "registration_id": registration["registration_id"],
        "expected_registration_revision": registration["registration_revision"],
        "expected_context_revision": registration["context_revision"],
    }


def actor_seed_fixture_csv(count):
    header = embedded.DEFAULT_CSV.splitlines(keepends=True)[0]
    rows = "".join(f"qa-running-{row},Fixture Actor {row},organization,[],fixture actor {row}\n"
                   for row in range(count))
    return header + rows.encode()


def start_actor_seed(session, registration, csv, rows, request_id):
    def call(operation, args):
        value, _ = session.request_json({"op": operation, "args": args}, registration=registration)
        return value

    ticket = call("dataset_upload_start", {"kind": "actor_catalog", "size_bytes": len(csv),
                                           "sha256": hashlib.sha256(csv).hexdigest()})
    upload_id = ticket["upload_path"].rstrip("/").rsplit("/", 1)[-1]
    uploaded, _ = session.upload_dataset_bytes(io.BytesIO(csv), upload_id, registration)
    require(uploaded == len(csv), "The synthetic Actor Seed upload was incomplete")
    staged = call("dataset_upload_finish", {"upload_id": upload_id})
    require(staged["row_count"] == rows, "The synthetic Actor Seed upload changed row count")
    receipt = call("seed_actors", {
        "request_id": request_id,
        "context": {**authorize(registration), "expected_configuration_revision": 0},
        "dataset": staged["dataset"],
    })
    job_id = receipt["job_id"]
    require(job_id and not receipt["already_completed"], "The synthetic Actor Seed was not accepted as a new job")
    return job_id


def observe_job(session, registration, job_id):
    jobs, _ = session.request_json({"op": "jobs_list", "args": {"sort": "newest"}},
                                   registration=registration)
    return next((row for row in jobs["rows"] if row["id"] == job_id), None)


def record_failed_seed_checkpoint(session, registration, job_id, evidence):
    with suppress(KeyError, OSError, ValueError):
        detail, _ = session.request_json({"op": "job_detail", "args": {"id": job_id}},
                                         registration=registration)
        result = detail.get("maintenance_result")
        if result and result.get("operation") == "actor_seed":
            evidence["failed_seed_checkpoint"] = {
                key: result[key] for key in ("processed", "total") if type(result.get(key)) is int
            }
    with suppress(KeyError, OSError, ValueError):
        page, _ = session.request_json({"op": "logs_page", "args": {"job_id": job_id, "limit": 12}},
                                       registration=registration)
        for entry in page["rows"]:
            message = entry["message"]
            if re.fullmatch(r"Validated actor catalog dataset \([0-9]+ records\)", message):
                evidence["seed_dataset_validated"] = True
            failure = re.fullmatch(
                r"Actor seed stopped at ([0-9]+) / ([0-9]+) committed rows(?: \(([0-9]+)%\))?: ([a-z_]+)",
                message,
            )
            if failure and failure[4] in SAFE_CATALOG_FAILURES:
                checkpoint = {"processed": int(failure[1]), "total": int(failure[2])}
                if failure[3] is not None:
                    checkpoint["percent"] = int(failure[3])
                evidence["failed_seed_checkpoint"] = checkpoint
                evidence["seed_failure"] = failure[4]


def until(probe, ready, description, *, timeout=90, interval=0.25):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = probe()
        if ready(value):
            return value
        time.sleep(interval)
    raise TimeoutError(description)


def report_diagnostics(logs):
    stages = set()
    shutdown_phases = []
    lines = ANSI.sub("", logs).splitlines()
    for line in lines:
        if "embedded_backend_shutdown_phase" in line:
            phases = CATALOG_PHASE.findall(line)
            if len(phases) == 1 and phases[0] in SHUTDOWN_PHASES and phases[0] not in shutdown_phases:
                shutdown_phases.append(phases[0])
        for code in CONTEXT_DIAGNOSTIC.findall(line):
            stages.add(("workstation_context", code, ()))
        for stage, code in DIAGNOSTIC.findall(line):
            details = DIAGNOSTIC_DETAIL.findall(line) + FIXED_DIAGNOSTIC_DETAIL.findall(line)
            stages.add((stage, code, tuple(sorted(details))))
    print(json.dumps({
        "qa_failure_stages": [
            {"stage": stage, "code": code, **dict(details)} for stage, code, details in sorted(stages)
        ],
        "backend_shutdown_phases": shutdown_phases,
        "diagnostic_log_lines": len(lines),
    }), file=sys.stderr)


def cited_finding(turn, kind, source_id, *, count=1):
    require(turn["state"] == "answered" and len(turn["findings"]) == count,
            f"{source_id} did not produce {count} cited observations")
    finding = turn["findings"][0]
    require(finding["source"] == {"kind": kind, "id": source_id},
            f"{source_id} answer cited a different source")
    require(0 <= finding["start"] < finding["end"]
            and finding["end"] - finding["start"] == len(finding["text"])
            and datetime.fromisoformat(finding["observed_at"]).tzinfo is not None,
            f"{source_id} answer lacks valid offsets or an observation time")
    return finding


def has_scoped_next_routes(turn, thread):
    routes = turn.get("next_routes")
    return (turn.get("thread") == thread and isinstance(routes, list) and len(routes) == 2
            and all(isinstance(route, dict) and route.get("id") and route.get("prompt")
                    and route.get("source") == thread.get("source") for route in routes)
            and routes[0]["id"] != routes[1]["id"] and routes[0]["prompt"] != routes[1]["prompt"])


def archived_turn(turn):
    return {key: value for key, value in turn.items() if key not in ("next_routes", "provisional_reply")}


def is_subject_clarification(turn):
    return (not turn["findings"] and not turn.get("next_routes") and not turn.get("used_previous_exchange")
            and turn.get("reply") in {
                "Which workstation subject should I check?",
                "What workstation subject should I check?",
            })


def host_utilization_text(label, value):
    whole, tenths = divmod(value, 10)
    return f"The {label} is {whole}.{tenths}%."


def host_pressure_texts(label, value):
    pressure = {"critical"} if value >= 950 else {"elevated"} if value >= 850 else {"normal"}
    # The pressure band uses the raw reading, which can round up to a displayed boundary.
    if value == 850:
        pressure.add("normal")
    elif value == 950:
        pressure.add("elevated")
    whole, tenths = divmod(value, 10)
    return {f"The {label} is {whole}.{tenths}% ({band} pressure)." for band in pressure}


def matches_host_pressure(finding):
    measurement = finding.get("measurement") or {}
    value = measurement.get("value")
    if measurement.get("unit") != "percent_tenths" or type(value) is not int or not 0 <= value <= 1000:
        return False
    label = finding["label"]
    return measurement.get("subject") == label and finding["text"] in host_pressure_texts(label, value)


def checked_inference_profile(overrides):
    require(isinstance(overrides, dict) and overrides.keys() <= DEFAULT_INFERENCE_PROFILE.keys(),
            "Unknown GPT-2 inference profile setting")
    require(all(type(value) is int for value in overrides.values()),
            "GPT-2 inference profile settings must be integers")
    profile = {**DEFAULT_INFERENCE_PROFILE, **overrides}
    if "thinking_input_max" not in overrides:
        profile["thinking_input_max"] = GPT2_POSITIONS - profile["trace_max"]
    for stage, reserve in (("thinking", profile["trace_max"]), ("writing", WRITING_OUTPUT_TOKENS)):
        require(0 < profile[f"{stage}_input_target"] <= profile[f"{stage}_input_max"] <= GPT2_POSITIONS - reserve,
                f"Invalid GPT-2 {stage} input budget")
    require(0 < profile["trace_target"] <= profile["trace_max"] <= THINKING_OUTPUT_TOKENS
            and profile["trace_max"] < profile["writing_input_max"],
            "Invalid GPT-2 trace or position budget")
    return profile


def require_context(turn, *, profile=DEFAULT_INFERENCE_PROFILE):
    usage = turn.get("context")
    windows_allowed = {profile["writing_input_target"], profile["writing_input_max"]}
    require(isinstance(usage, dict) and usage.get("window_tokens") in windows_allowed,
            "terminal turn lacks its model context window")
    peak = usage.get("peak_input_tokens")
    windows = usage.get("model_windows")
    require(type(peak) is int and type(windows) is int
            and 0 < peak <= usage["window_tokens"] and 0 < windows <= 48,
            "terminal turn has incorrect model context usage")
    return usage


def require_two_pass(turn, events, *, profile=DEFAULT_INFERENCE_PROFILE):
    usage = require_context(turn, profile=profile)
    trace = turn.get("thinking_trace")
    require(turn.get("model_target") == "gpt2-small" and isinstance(trace, dict)
            and isinstance(trace.get("text"), str) and trace["text"].strip(),
            "verified GPT-2 Small turn omitted its accepted trace")
    thinking_input = trace.get("input_tokens")
    thinking_window = trace.get("input_window_tokens")
    trace_tokens = trace.get("output_tokens")
    writing_tokens = turn.get("writing_output_tokens")
    require(type(thinking_window) is int
            and thinking_window in {profile["thinking_input_target"], profile["thinking_input_max"]}
            and type(thinking_input) is int and 0 < thinking_input <= thinking_window
            and type(trace_tokens) is int and 0 < trace_tokens <= profile["trace_max"]
            and thinking_input + trace_tokens <= GPT2_POSITIONS
            and type(writing_tokens) is int and 0 < writing_tokens <= WRITING_OUTPUT_TOKENS
            and usage["peak_input_tokens"] + writing_tokens <= GPT2_POSITIONS,
            "GPT-2 pass token counts exceed the runtime profile")
    require(type(trace.get("thinking_duration_ms")) is int and trace["thinking_duration_ms"] >= 0
            and type(turn.get("writing_duration_ms")) is int and turn["writing_duration_ms"] >= 0
            and trace["thinking_duration_ms"] <= turn["response_time_ms"],
            "GPT-2 timing did not identify the accepted planning attempt")
    trace_events = [event for event in events if event.get("thinking_trace")]
    require(len(trace_events) == 1 and trace_events[0]["state"] == "running"
            and trace_events[0]["stage"] == "writing" and trace_events[0]["thinking_trace"] == trace,
            "the accepted trace and timing did not commit with Writing")
    return trace


GUIDED_STARTERS = {
    "cpu": "How much CPU are we using?",
    "job-progress": "How far along is the running job?",
    "memory": "How much memory is in use?",
    "notifications": "How many unread notifications are in my Inbox?",
    "resources": "What is our resource usage?",
    "running-jobs": "What jobs are running?",
    "status": "What is the current workstation status?",
}


def general_question(guided, starter, legacy_question):
    """Only the guided protocol sends the canonical question and starter identifier."""
    if guided:
        return {"question": GUIDED_STARTERS[starter], "starter": starter}
    return {"question": legacy_question}


def general_overview_checks(findings, seed_source):
    """Check the overview citations without retaining their prose or identifiers."""
    health_source = {"kind": "readiness", "id": "workstation_status_checks"}
    pressure_source = {"kind": "host_metric", "id": "resource_pressure"}
    pressure = next((entry for entry in findings if entry["source"] == pressure_source), None)
    active = [entry for entry in findings if entry["source"] == seed_source]
    return {
        "readiness_citation": any(entry["source"] == health_source for entry in findings),
        "resource_pressure_citation": pressure is not None,
        "resource_pressure_format": pressure is not None
        and pressure["text"].startswith("On the API host, CPU is ")
        and ", memory is " in pressure["text"] and ", and disk is " in pressure["text"],
        "one_seed_citation": len(active) == 1,
        "seed_reported_running": len(active) == 1 and "running" in active[0]["text"],
        "allowed_citation_kinds": all(entry["source"]["kind"] in {"readiness", "job", "job_count", "host_metric"}
                                      for entry in findings),
        "current_provenance": all(entry.get("provenance") == {"kind": "current"} for entry in findings),
        "job_logs_excluded": all(not entry["label"].startswith("Job log recorded ") for entry in findings),
    }


def source_thread(source, launch_id=None):
    if launch_id is None:
        return {"kind": "source", "source": source}
    return {"kind": "source_instance", "source": source, "instance_id": launch_id}


def source_thread_open_payload(scope):
    payload = {"source": scope["source"]}
    if "instance_id" in scope:
        payload["launch_id"] = scope["instance_id"]
    return payload


def settled_turn(request, context, case, question, *, source=None, inbox_notifications=None, mode="operational",
                 next_route=None, thread=None, starter=None, shortcut=False, profile=DEFAULT_INFERENCE_PROFILE):
    prefix = SHORTCUT_REQUEST_ID_PREFIX if shortcut else ""
    payload = {"request_id": f"{prefix}inbox-qa-smoke-{case}", "context": context, "question": question}
    if source is not None:
        payload["source"] = source
    if inbox_notifications is not None:
        payload["inbox_notifications"] = inbox_notifications
    if next_route is not None:
        payload["next_route"] = next_route
    if starter is not None:
        payload["starter"] = starter
    if thread is not None:
        payload["thread"] = thread
    accepted = request("turns", payload, expected=(200, 201, 202))
    query = {"turn_id": accepted["turn_id"], "after": 0, "wait_seconds": 0}
    accepted = until(lambda: request("events", query=query)["turn"],
                     lambda turn: turn["state"] in TERMINAL,
                     f"{case} did not complete the local inference turn", timeout=45)
    require(accepted["state"] == "answered" and accepted.get("reply"),
            f"{case} did not return a generated reply")
    require(bool(accepted["findings"]) == (mode != "dialogue"),
            f"{case} did not match the expected grounding scope")
    require(type(accepted.get("response_time_ms")) is int and accepted["response_time_ms"] >= 0,
            f"{case} terminal turn omitted its response duration")
    usage = require_context(accepted, profile=profile)
    require(usage["model_windows"] == 1 and accepted.get("model_target") and accepted.get("model_generation"),
            f"{case} did not use one input window on its selected generator")
    page = request("events", query=query)
    require_two_pass(accepted, page["events"], profile=profile)
    require(page["turn"] == accepted and not page["gap"], f"{case} admission differed from its event snapshot")
    require(not accepted.get("provisional_reply") and not any(event.get("provisional_delta") for event in page["events"]),
            f"{case} retained provisional text after the terminal event")
    require([event["sequence"] for event in page["events"]] == list(range(1, accepted["cursor"] + 1)),
            f"{case} event cursor skipped a sequence")
    require([event["sequence"] for event in page["events"] if event["state"] in TERMINAL] == [accepted["cursor"]],
            f"{case} did not emit exactly one terminal event")
    work_stages = list(dict.fromkeys(event["stage"] for event in page["events"] if "stage" in event))
    require(work_stages == ["working", "thinking", "writing"] and "stage" not in accepted,
            f"{case} did not retain the ordered execution stages")
    require([event["finding"] for event in page["events"] if event["finding"]] == accepted["findings"],
            f"{case} event evidence differs from the frozen answer")
    require(request("latest") == accepted, f"{case} latest changed the frozen answer")
    require(request("turns", payload, expected=(200, 201, 202)) == accepted, f"{case} replay changed the answer")
    cancel = {"context": context, "turn_id": accepted["turn_id"]}
    require(request("cancel", cancel) == accepted, f"{case} Stop changed a grounded terminal answer")
    resume = {**query, "after": accepted["cursor"]}
    require(request("events", query=resume) == {"turn": accepted, "events": [], "gap": False},
            f"{case} terminal replay emitted another event")

    return accepted


def cited_metric(turn, source_id, label, *, previous=None):
    finding = cited_finding(turn, "host_metric", source_id, count=2 if previous else 1)
    measurement = finding["measurement"]
    value = measurement["value"]
    subject = f"API host {label}"
    require(type(value) is int and 0 <= value <= 1000
            and measurement == {"subject": subject, "unit": "percent_tenths", "value": value},
            f"{source_id} evidence does not contain a valid utilization measurement")
    if turn.get("thread") == GENERAL_THREAD:
        require(finding["label"] == subject and matches_host_pressure(finding),
                f"{source_id} answer differs from its frozen pressure measurement")
    else:
        require(finding["label"] == subject and finding["text"] == host_utilization_text(subject, value),
                f"{source_id} answer differs from its frozen measurement")
    if previous:
        prior = turn["findings"][1]
        prior_whole, prior_tenths = divmod(previous["value"], 10)
        also = "also " if previous["value"] == value else ""
        require(prior["source"] == finding["source"] and prior["label"] == "Previous observation"
                and prior["observed_at"] == previous["observed_at"]
                and prior["measurement"] == {**measurement, "value": previous["value"]}
                and prior["text"] == f"The previous observation was {also}{prior_whole}.{prior_tenths}%.",
                f"{source_id} did not cite the immediately preceding comparable observation")
    return {"value": value, "unit": measurement["unit"], "observed_at": finding["observed_at"]}


def cited_running_jobs(turn, active_jobs):
    finding = cited_finding(turn, "job_count", "running")
    job_noun = "job" if active_jobs == 1 else "jobs"
    require(finding["text"] == f"This workstation has {active_jobs} running {job_noun}."
            and finding["measurement"] == {
                "subject": "Running workstation jobs", "unit": "jobs", "value": active_jobs,
            },
            "Inbox running-job count differs from the registered workstation dashboard")


def cancel_running_embedded_turn(request, registration, model, *, draft=False):
    context = authorize(registration)
    before = request("settings")
    require(not before["enabled"] and before["phase"] == "off", "Gated fixture must start with QA off")
    request("settings", {"context": context, "expected_revision": before["revision"], "enabled": True})
    until(lambda: request("settings"), lambda value: value["phase"] == "ready",
          "Gated worker did not warm", timeout=110)
    active = model()
    require(len(active) == 1, "Expected one isolated gated worker")
    worker, = active
    with release_isolated_gate(model, worker) as release:
        release()
    case = "draft" if draft else "finding"
    # A mixed overview holds all of its findings until the terminal reply.
    turn = request("turns", {"request_id": f"inbox-qa-smoke-cancel-{case}", "context": context,
                             "question": "hi" if draft else FINDING_QUESTION}, expected=(200, 201, 202))
    turn_id = turn["turn_id"]
    query = {"turn_id": turn_id, "after": 0, "wait_seconds": 0}
    page = until(lambda: request("events", query=query),
                 lambda value: value["turn"].get("provisional_reply" if draft else "findings")
                 or value["turn"]["state"] in TERMINAL,
                 f"Gated worker did not deliver a {case} before Stop", timeout=90)
    held = page["turn"]
    require(not page["gap"] and held["state"] == "running" and held["turn_id"] == turn_id,
            f"The {case} gate did not retain the Running turn before Stop ({held['state']})")
    require(model() == [worker], f"The isolated worker changed while the Running {case} was paused")
    if draft:
        deltas = [event["provisional_delta"] for event in page["events"] if event.get("provisional_delta")]
        require(len(deltas) == 1 and held.get("provisional_reply") == deltas[0] and not held["findings"],
                "The first conversational delta was not visible in the Running turn")
    else:
        require(len(held["findings"]) == 1
                and held["findings"][0]["source"] == {"kind": "readiness", "id": "actor_catalog"}
                and any(event.get("finding") for event in page["events"]),
                "The first frozen finding was not visible in the Running turn")
    canceled = request("cancel", {"context": context, "turn_id": turn_id})
    require(canceled["turn_id"] == turn_id and canceled["state"] == "canceled"
            and canceled["cursor"] == held["cursor"] + 1 and canceled["findings"] == held["findings"]
            and not canceled.get("provisional_reply") and not canceled.get("reply"),
            "Stop did not seal the held turn, clear the draft, and preserve committed findings")
    if model() == [worker]:
        try:
            os.kill(worker, signal.SIGUSR1)
        except ProcessLookupError:
            # The coordinator may already have reaped the canceled worker.
            pass
    result = request("events", query=query)
    terminal = [event for event in result["events"] if event["state"] in TERMINAL]
    require(not result["gap"] and result["turn"] == canceled and canceled["turn_id"] == turn_id
            and canceled["state"] == "canceled" and len(terminal) == 1
            and terminal[0]["state"] == "canceled" and terminal[0]["sequence"] == canceled["cursor"]
            and not any(event.get("provisional_delta") for event in result["events"])
            and [event["sequence"] for event in result["events"]] == list(range(1, canceled["cursor"] + 1)),
            "Stop did not retain exactly one canceled terminal event for the Running turn")
    replay = request("events", query={**query, "after": canceled["cursor"]})
    require(not replay["gap"] and not replay["events"] and replay["turn"] == canceled,
            "Canceled terminal replay changed or duplicated an event")
    if draft:
        return {"first_draft_while_running": True, "cancelled_draft_terminal_events": len(terminal),
                "cancelled_draft_terminal_state": canceled["state"], "cancelled_draft_scrubbed": True}
    return {"cancelled_terminal_events": len(terminal), "cancelled_terminal_state": canceled["state"]}


@contextmanager
def isolated_worker_signals(model, worker):
    # Linux pins the original process across both turns. The fixture callback also
    # checks executable path and companion ancestry before signaling on either OS.
    pidfd = os.pidfd_open(worker) if sys.platform == "linux" else None

    def send(value):
        require(model() == [worker], "The original isolated fixture worker is no longer resident")
        if pidfd is not None:
            signal.pidfd_send_signal(pidfd, value)
        else:
            os.kill(worker, value)

    try:
        yield send
    finally:
        if pidfd is not None:
            os.close(pidfd)


@contextmanager
def release_isolated_gate(model, worker):
    with isolated_worker_signals(model, worker) as send:
        def release():
            send(signal.SIGUSR1)

        try:
            yield release
        except Exception:
            # Unblock the verified fixture before companion teardown, preserving the test failure.
            with suppress(OSError, ValueError, subprocess.SubprocessError):
                release()
            raise


def expired_operational_turn_keeps_generator(request, registration, model):
    context = authorize(registration)
    before = request("settings")
    require(not before["enabled"] and before["phase"] == "off", "Expiry fixture must start with QA off")
    updated = request("settings", {"context": context, "expected_revision": before["revision"], "enabled": True})
    ready = ready_model(request, "gpt2-small", updated=updated)
    workers = model()
    require(len(workers) == 1, "Expected one isolated gated worker for evidence expiry")
    worker, = workers

    def submit(case, question):
        turn = request("turns", {"request_id": f"inbox-qa-smoke-{case}", "context": context,
                                 "question": question}, expected=(200, 201, 202))
        return {"turn_id": turn["turn_id"], "after": 0, "wait_seconds": 0}

    with release_isolated_gate(model, worker) as release:
        release()
        started = time.monotonic()
        query = submit("expired-operational-turn", FINDING_QUESTION)
        held = until(lambda: request("events", query=query),
                     lambda page: page["turn"]["findings"] or page["turn"]["state"] in TERMINAL,
                     "Expiry gate did not produce a Running finding", timeout=8, interval=0.1)
        require(not held["gap"] and held["turn"]["state"] == "running"
                and len(held["turn"]["findings"]) == 1
                and held["turn"]["findings"][0]["source"] == {"kind": "readiness", "id": "actor_catalog"},
                "The operational turn did not reach the fixture gate before expiring")
        expired = until(lambda: request("events", query=query), lambda page: page["turn"]["state"] in TERMINAL,
                        "Held operational evidence did not expire", timeout=7, interval=0.1)
        expired_at = time.monotonic()
        turn = expired["turn"]
        terminal = [event for event in expired["events"] if event["state"] in TERMINAL]
        require(not expired["gap"] and turn["state"] == "insufficient_context" and not turn.get("reply")
                and turn.get("limitation") == "observation_expired" and not turn.get("thinking_trace")
                and not turn.get("provisional_reply") and len(terminal) == 1
                and not any(event.get("provisional_delta") or event.get("thinking_trace")
                            for event in expired["events"])
                and all(finding in held["turn"]["findings"] for finding in turn["findings"]),
                "Expired evidence retained a stale reply or published a new finding")

        # Hold through a full 12-second permit and beyond the former two-second drain,
        # leaving headroom before the worker's existing 25-second Ask bound.
        hold_seconds = 13
        require(expired_at - started + hold_seconds < 21, "The expiry fixture exhausted its Ask deadline headroom")
        time.sleep(hold_seconds)
        require(request("events", query=query) == expired, "The expired current turn changed while the worker was held")
        release()
        held_ms = round((time.monotonic() - expired_at) * 1000)

        next_query = submit("greeting-after-expiry", "hi")
        draft = until(lambda: request("events", query=next_query),
                      lambda page: page["turn"].get("provisional_reply") or page["turn"]["state"] in TERMINAL,
                      "The original worker did not produce a greeting draft after expiry", timeout=20, interval=0.1)
        require(not draft["gap"] and draft["turn"]["state"] == "running" and draft["turn"].get("provisional_reply"),
                "The follow-up greeting did not reach the same worker's draft gate")
        release()
        follow_up = until(lambda: request("events", query=next_query)["turn"],
                          lambda value: value["state"] in TERMINAL,
                          "The greeting worker did not complete after release", timeout=15, interval=0.1)
        require(follow_up["state"] == "answered" and follow_up.get("reply") and not follow_up["findings"]
                and follow_up.get("model_generation") == ready["generation"] and model() == [worker],
                "The greeting did not finish on the original warm generator after evidence expired")
        require_context(follow_up)
        retained = next((saved for saved in request("history") if saved["turn_id"] == turn["turn_id"]), None)
        require(retained == turn, "Late worker frames changed the expired turn in history")

    return {"expired_operational_terminal_state": turn["state"], "expired_operational_replay_stable": True,
            "expired_operational_worker_reused": True, "expired_operational_held_after_terminal_ms": held_ms,
            "post_expiry_greeting_state": follow_up["state"]}


def attached_job_expiry_keeps_generator(session, registration, request, model, evidence):
    context = authorize(registration)
    before = request("settings")
    require(before["phase"] == "off", "The attached-job fixture must start with inference off")
    updated = request("settings", {"context": context, "expected_revision": before["revision"], "enabled": True})
    ready = ready_model(request, "gpt2-small", updated=updated)
    workers = model()
    require(len(workers) == 1, "Expected one verified worker for the attached-job fixture")
    worker, = workers

    job_id = start_actor_seed(session, registration, actor_seed_fixture_csv(RUNNING_SEED_ROWS),
                              RUNNING_SEED_ROWS, "qa-live-seed-with-notification")
    source = {"kind": "job", "id": job_id}

    def job():
        row = observe_job(session, registration, job_id)
        if row:
            evidence["observed_seed_state"] = row["state"]
            evidence["observed_seed_rows"] = row.get("progress_done")
            if row.get("error_summary") in SAFE_CATALOG_FAILURES:
                evidence["seed_failure"] = row["error_summary"]
            if row["state"] == "failed":
                record_failed_seed_checkpoint(session, registration, job_id, evidence)
        return row

    running = until(job, lambda row: row and (row["state"] in TERMINAL_JOB_STATES
                    or row["state"] == "running" and (row.get("progress_done") or 0) > 0),
                    "The synthetic seed did not commit progress while running", timeout=60)
    require(running["state"] == "running" and running["progress_total"] == RUNNING_SEED_ROWS
            and 0 < running["progress_done"] < RUNNING_SEED_ROWS,
            "The synthetic seed did not establish a running job with committed rows")
    evidence["started_with_running_seed"] = True

    guided = ready.get("supports_guided_inbox", False)
    scope = source_thread(source, "qa-smoke-attach-expiry" if guided else None)
    general = GENERAL_THREAD
    opened = request("open_thread", source_thread_open_payload(scope))
    require(opened["scope"] == scope and opened["title"] == "Seed Actor Catalog",
            "The notification failed to open its short-named job thread")
    payload = {"request_id": f"{SHORTCUT_REQUEST_ID_PREFIX}qa-attached-job-expired-thinking",
               "context": context, "thread": scope, "source": source, "question": JOB_DETAILS_QUESTION}
    def submit(payload):
        accepted = request("turns", payload, expected=(200, 201, 202))
        return {"turn_id": accepted["turn_id"], "after": 0, "wait_seconds": 0}

    def finish_scoped_turn(payload, release):
        query = submit(payload)
        page = until(lambda: request("events", query=query), lambda page: page["turn"].get("stage") == "writing"
                     or page["turn"]["state"] in TERMINAL, "The attached question did not reach Writing", timeout=10,
                     interval=0.1)
        require(page["turn"].get("stage") == "writing", "The attached question terminated before Writing")
        release()
        page = until(lambda: request("events", query=query), lambda page: page["turn"]["state"] in TERMINAL,
                     "The attached question did not settle after Writing was released", timeout=12, interval=0.1)
        turn = page["turn"]
        require(turn["state"] == "answered" and turn.get("reply") and not page["gap"]
                and turn["thread"] == payload["thread"], "The question did not answer in its requested thread")
        require_two_pass(turn, page["events"])
        require([event["finding"] for event in page["events"] if event["finding"]] == turn["findings"],
                "The scoped answer and its event evidence disagree")
        return turn

    def check_progress(turn, before, after):
        finding = cited_finding(turn, "job", job_id)
        progress = re.search(
            r"\bis (running|completed)\. Recorded progress is ([0-9]+) of ([0-9]+) actor rows processed \(([0-9]+)%\)\.",
            finding["text"],
        )
        require(progress is not None and int(progress[3]) == RUNNING_SEED_ROWS and after is not None
                and before["progress_done"] <= int(progress[2]) <= after["progress_done"]
                and int(progress[4]) == int(progress[2]) * 100 // RUNNING_SEED_ROWS
                and progress[1] in {before["state"], after["state"]}
                and finding.get("provenance") == {"kind": "current"} and finding["text"] in turn["reply"],
                "The current reply did not use the exact job status, counters, and percentage from its source")
        return finding, int(progress[2])

    with release_isolated_gate(model, worker) as release:
        started = time.monotonic()
        query = submit(payload)
        expired = until(lambda: request("events", query=query), lambda page: page["turn"]["state"] in TERMINAL,
                        "The held Thinking turn never expired", timeout=12, interval=0.1)
        turn = expired["turn"]
        availability = request("settings")
        same_worker = model() == [worker]
        evidence.update(expired_state=turn["state"], limitation=turn.get("limitation"),
                        expired_ms=round((time.monotonic() - started) * 1000),
                        phase_after_expiry=availability["phase"],
                        availability_reason=availability.get("availability_reason"),
                        same_worker_after_expiry=same_worker)
        terminal = [event["sequence"] for event in expired["events"] if event["state"] in TERMINAL]
        require(not expired["gap"] and any(event.get("stage") == "thinking" for event in expired["events"])
                and turn["state"] == "insufficient_context" and turn.get("limitation") == "observation_expired"
                and terminal == [turn["cursor"]] and not turn.get("reply") and not turn.get("thinking_trace")
                and not any(event.get("thinking_trace") or event.get("provisional_delta") for event in expired["events"]),
                "The attached-job turn did not expire during Thinking with its result withheld")
        require(same_worker and availability["phase"] == "ready",
                "A Thinking evidence expiry interrupted the verified worker")
        release()

        before_retry = until(job, lambda row: row and (row["state"] in TERMINAL_JOB_STATES
                             or row["state"] == "running" and row.get("progress_done") is not None),
                             "The running seed did not expose progress for the attached reply", timeout=40)
        require(before_retry["state"] in {"running", "completed"}
                and before_retry["progress_total"] == RUNNING_SEED_ROWS,
                "The seed did not report progress and its expected total for the attached retry")
        retried = finish_scoped_turn({**payload, "request_id": "qa-attached-job-fresh-after-expiry",
                                     "question": "Can you show the current progress of this task?"}, release)
        retry_finding, retry_rows = check_progress(retried, before_retry, job())

        before_followup = until(job, lambda row: row and (row["state"] in TERMINAL_JOB_STATES
                                or (row.get("progress_done") or 0) > retry_rows),
                                "The seed did not advance before the same-thread follow-up", timeout=20)
        followup = finish_scoped_turn({**payload, "request_id": "qa-attached-job-progress-followup",
                                      "question": "How many rows has this job processed now?"}, release)
        finding, followup_rows = check_progress(followup, before_followup, job())

        before_general = job()
        require(before_general is not None and before_general["state"] == "running",
                "The synthetic job finished before the General progress check")
        general_progress = finish_scoped_turn({
            "request_id": "qa-general-implicit-job-progress", "context": context,
            "thread": general, **general_question(guided, "job-progress", "How far along is the running job?"),
        }, release)
        before_overview = job()
        _, general_rows = check_progress(general_progress, before_general, before_overview)

        overview = finish_scoped_turn({
            "request_id": "qa-general-workstation-overview", "context": context,
            "thread": general, **general_question(guided, "status", "What is our workstation status right now?"),
        }, release)
        overview_checks = general_overview_checks(overview["findings"], source)
        failed_checks = [check for check, passed in overview_checks.items() if not passed]
        if failed_checks:
            evidence["general_overview_checks"] = overview_checks
            evidence["general_overview_seed_before"] = {
                "state": before_overview["state"], "progress_done": before_overview["progress_done"],
            }
            with suppress(KeyError, OSError, ValueError):
                after_overview = job()
                if after_overview is not None:
                    evidence["general_overview_seed_after"] = {
                        "state": after_overview["state"], "progress_done": after_overview.get("progress_done"),
                    }
            raise ValueError(f"General overview failed evidence checks ({', '.join(failed_checks)})")
        general_context = require_context(overview)
        require(general_context["window_tokens"] == DEFAULT_INFERENCE_PROFILE["writing_input_target"],
                "A short General overview needed the expanded Writing context")
        logs_request = {
            "request_id": "qa-general-forbidden-job-logs", "context": context,
            "thread": general, "question": "Could you show the latest log for our running job?",
        }
        general_turns = [overview, general_progress]
        if guided:
            request("turns", logs_request, expected=400)
        else:
            logs = finish_scoped_turn(logs_request, release)
            require(is_subject_clarification(logs),
                    "General used operational logs to answer a direct request for them")
            general_turns.insert(0, logs)
        require(not any(turn.get("used_previous_exchange") for turn in general_turns)
                and request("thread_history", general) == list(map(archived_turn, general_turns)),
                "General reused a previous exchange or failed to retain each reply's own evidence")

    require(datetime.fromisoformat(finding["observed_at"]) > datetime.fromisoformat(retry_finding["observed_at"]),
            "The same job thread reused the preceding turn's observation")
    require(retried["model_generation"] == followup["model_generation"] == ready["generation"] and model() == [worker]
            and request("settings")["phase"] == "ready", "The fresh scoped questions required a different worker")
    retained = request("thread_history", scope)
    require(retained == list(map(archived_turn, [followup, retried, turn])),
            "The saved thread changed the evidence paired with either reply")
    evidence.update(retry_state=retried["state"], retry_rows=retry_rows, total_rows=RUNNING_SEED_ROWS,
                    worker_reused_for_retry=True, late_result_discarded=True,
                    followup_rows=followup_rows, same_thread_sources_refreshed=True,
                    general_progress_rows=general_rows, general_health_and_active_job_states=True,
                    general_overview_resource_pressure=True,
                    general_operational_logs_excluded=True,
                    general_overview_writing_context=general_context)
    stop_model(request, registration, model, ready)


def ready_model(request, target, *, updated=None, stages=None):
    if stages is None:
        stages = set()

    def observe(value):
        if value.get("startup_stage"):
            stages.add(value["startup_stage"])
        return value

    if updated is not None:
        observe(updated)
    return until(lambda: observe(request("settings")),
                 lambda value: value["phase"] == "ready" and value["model_target"] == target,
                 f"{target} QA worker did not warm", timeout=110, interval=0.1)


def stop_model(request, registration, model, settings):
    request("settings", {"context": authorize(registration), "expected_revision": settings["revision"],
                         "enabled": False})
    until(lambda: request("settings"), lambda value: value["phase"] == "off",
          "QA did not finish unloading", timeout=40)
    require(not model(), "Off retained a live model process")


def exercise(request, registration, model, readiness, running_jobs):
    """Run the QA lifecycle over the packaged companion's private socket."""
    before = request("settings")
    require(not before["enabled"] and before["phase"] == "off", "QA did not default to Off")
    require(before["generator"]["preference"] == "gpt2_small", "QA did not default to GPT-2 Small")
    require(not model(), "Off retained a live model process")
    require(request("latest") is None, "Off exposes an exchange")
    turn = {"request_id": "inbox-qa-smoke-1", "context": authorize(registration), "question": SUMMARY_QUESTION}
    request("turns", turn, expected=503)

    revision = before["revision"]
    started = time.monotonic()
    updated = request("settings", {"context": authorize(registration), "expected_revision": revision, "enabled": True})
    stages = set()
    try:
        current = ready_model(request, "gpt2-small", updated=updated, stages=stages)
    except TimeoutError:
        current = request("settings")
        phase = current.get("phase")
        if phase not in {"off", "starting", "ready", "stopping", "unavailable"}:
            phase = "unknown"
        raise TimeoutError(f"QA worker did not warm (last phase {phase})") from None
    ready_ms = round((time.monotonic() - started) * 1000, 1)
    active = model()
    require(len(active) == 1, "Ready did not retain one live model process")
    worker_rss_bytes = embedded.read_process_rss_bytes(active[0])
    require(readiness(), "QA warm-up blocked normal workstation readiness")

    started = time.monotonic()
    accepted = request("turns", turn, expected=(200, 201, 202))
    admission_ms = round((time.monotonic() - started) * 1000, 1)
    turn_id = accepted["turn_id"]
    replay = request("turns", turn, expected=(200, 201, 202))
    require(replay["turn_id"] == turn_id, "the replay admitted another turn")
    request("turns", {**turn, "question": "Different question"}, expected=409)
    cursor = 0
    terminal_events = 0
    observed_states = set()
    first_finding_ms = None
    deadline = time.monotonic() + 90
    while time.monotonic() < deadline:
        page = request("events", query={"turn_id": turn_id, "after": cursor, "wait_seconds": 4})
        snapshot = page["turn"]
        require(snapshot["turn_id"] == turn_id and not page["gap"], "event cursor could not resume")
        for event in page["events"]:
            require(event["sequence"] == cursor + 1, "event sequence is not consecutive")
            cursor = event["sequence"]
            if first_finding_ms is None and event.get("finding"):
                first_finding_ms = round((time.monotonic() - started) * 1000, 1)
            terminal_events += int(event["state"] in TERMINAL)
            if event["state"] in TERMINAL | {"queued", "running"}:
                observed_states.add(event["state"])
        if snapshot["state"] in TERMINAL:
            break
    else:
        raise TimeoutError("QA turn did not finish")
    completed_ms = round((time.monotonic() - started) * 1000, 1)
    if snapshot["state"] != "answered" or first_finding_ms is None:
        print(json.dumps({"qa_smoke_stage": "first_turn_terminal", "state": snapshot["state"],
                          "observed_states": sorted(observed_states), "finding_count": len(snapshot["findings"]),
                          "model_warm_ms": ready_ms, "admission_ms": admission_ms,
                          "completion_ms": completed_ms}), file=sys.stderr)
    require(terminal_events == 1 and snapshot["cursor"] == cursor, "terminal delivery was not exactly once")
    require(snapshot["state"] == "answered" and first_finding_ms is not None and not snapshot.get("provisional_reply"),
            "real local checkpoint did not seal a cited answer")
    first_events = request("events", query={"turn_id": turn_id, "after": 0, "wait_seconds": 0})["events"]
    first_trace = require_two_pass(snapshot, first_events)
    require(list(dict.fromkeys(event["stage"] for event in first_events if "stage" in event))
            == ["working", "thinking", "writing"], "the packaged default turn skipped an execution stage")
    model_context = require_context(snapshot)
    require(model_context["model_windows"] == 1, "operational reply did not use a single model input window")
    require(1 <= len(snapshot["findings"]) <= 3, "QA finding count exceeds its contract")
    for finding in snapshot["findings"]:
        require(0 <= finding["start"] < finding["end"]
                and finding["end"] - finding["start"] == len(finding["text"])
                and finding["observed_at"] and finding["source"]["id"]
                and finding["source"]["kind"] == "readiness", "invalid readiness citation")
        require(re.search(r"\b\d{4}-\d{2}-\d{2}|\b\d{2}:\d{2}:\d{2}", finding["text"]) is None,
                "the real-model summary leaked an observation timestamp into its answer")
    require(request("latest") == snapshot, "latest exchange differs from event snapshot")
    resumed = request("events", query={"turn_id": turn_id, "after": cursor, "wait_seconds": 0})
    require(not resumed["events"] and resumed["turn"] == snapshot, "terminal replay duplicated an event")
    require(readiness(), "ordinary readiness failed after QA inference")
    print(json.dumps({"qa_smoke_stage": "first_turn_answered", "model_warm_ms": ready_ms,
                      "admission_ms": admission_ms, "first_cited_finding_ms": first_finding_ms,
                      "completion_ms": completed_ms, "warm_model_rss_bytes": worker_rss_bytes,
                      "thinking_ms": first_trace["thinking_duration_ms"],
                      "thinking_window_tokens": first_trace["input_window_tokens"],
                      "thinking_input_tokens": first_trace["input_tokens"],
                      "thinking_output_tokens": first_trace["output_tokens"],
                      "writing_input_tokens": model_context["peak_input_tokens"],
                      "writing_output_tokens": snapshot["writing_output_tokens"]}),
          file=sys.stderr)

    follow_up = request("turns", {**turn, "request_id": "inbox-qa-smoke-2"}, expected=(200, 201, 202))
    follow_up_id = follow_up["turn_id"]
    require(follow_up_id != turn_id, "the next exchange reused the previous turn")
    next_turn = until(
        lambda: request("events", query={"turn_id": follow_up_id, "after": 0, "wait_seconds": 0})["turn"],
        lambda value: value["state"] in TERMINAL, "fresh-evidence turn did not finish")
    require(next_turn["state"] == "answered" and next_turn["findings"], "fresh evidence did not support the follow-up")
    next_events = request("events", query={"turn_id": follow_up_id, "after": 0, "wait_seconds": 0})["events"]
    require_two_pass(next_turn, next_events)

    def observed(finding):
        return datetime.fromisoformat(finding["observed_at"].replace("Z", "+00:00"))

    require(min(map(observed, next_turn["findings"])) > max(map(observed, snapshot["findings"])),
            "the follow-up reused an observation from before the previous terminal turn")

    context = authorize(registration)

    def ask(case, question, *, mode="operational"):
        return settled_turn(request, context, case, question, mode=mode)

    def check_status_group(question, group, prior_observation):
        status_turn = ask(f"{group}-status-checks", question)
        findings = status_turn["findings"]
        require(status_turn["state"] == "answered" and status_turn["question"] == question
                and 1 <= len(findings) <= 3,
                f"{group} status checks did not return a bounded readiness answer")
        summary = findings[0]
        require(summary["source"] == {"kind": "readiness", "id": "workstation_status_checks"}
                and group in summary["text"].casefold(),
                f"{group} status checks omitted the aggregate readiness finding")
        for finding in findings:
            observed_at = observed(finding)
            require(finding["source"]["kind"] == "readiness"
                    and 0 <= finding["start"] < finding["end"]
                    and finding["end"] - finding["start"] == len(finding["text"])
                    and observed_at.tzinfo is not None
                    and observed_at > prior_observation,
                    f"{group} status checks lacked fresh, valid readiness evidence")
        return findings

    registration_turn = settled_turn(
        request, context, "registration-notice", "What happened with this readiness check?",
        source={"kind": "readiness", "id": "registration"},
    )
    registration_finding = cited_finding(registration_turn, "readiness", "registration")
    require(registration_finding["text"]
            == "Registration is ready. The workstation registration was verified for this request.",
            "selected registration answer did not cite the verified caller")

    unresolved = check_status_group(
        "what are the current unresolved status checks about?", "unresolved", observed(registration_finding),
    )
    catalog_finding = next((finding for finding in unresolved[1:]
                            if finding["source"]["id"] == "actor_catalog"), None)
    require("Actor catalog" in unresolved[0]["text"] and catalog_finding is not None
            and catalog_finding["text"]
            == "Actor catalog is not ready. No completed seed was verified, and existing records may remain.",
            "unresolved status checks did not preserve the actual Actor catalog seed status")
    passed = check_status_group(
        "what are tthe green status check?", "passed", max(map(observed, unresolved)),
    )
    passed_summary = passed[0]["text"].casefold()
    require("gateway" in passed_summary and "registration" in passed_summary,
            "passed status checks omitted the ready gateway or verified registration")
    require("actor catalog" not in passed_summary,
            "passed status checks included the unseeded Actor catalog")

    active_jobs = running_jobs()
    jobs = ask("jobs", "any jobs running?")
    cited_running_jobs(jobs, active_jobs)
    questions = (
        ("cpu", "What is the current CPU utilization?", "CPU usage"),
        ("memory", "What is the current memory usage?", "memory usage"),
        ("disk", "What is the current disk usage?", "storage volume usage"),
    )
    readings = {}
    for source_id, metric_question, label in questions:
        metric = ask(source_id, metric_question)
        readings[source_id] = cited_metric(metric, source_id, label)
    memory_again = ask("memory-follow-up", "How much memory consumption we are at?")
    readings["memory_follow_up"] = cited_metric(memory_again, "memory", "memory usage")
    require(datetime.fromisoformat(readings["memory_follow_up"]["observed_at"])
            > datetime.fromisoformat(readings["memory"]["observed_at"]),
            "memory follow-up reused the previous observation timestamp")
    greeting = ask("greeting", "hi", mode="dialogue")
    require(greeting.get("notice") == "greeting" and not greeting["findings"],
            "greeting did not receive a friendly reply without citations")
    worker, = model()
    dialogue_rss_bytes = embedded.read_process_rss_bytes(worker)
    preceding = readings["memory_follow_up"]
    follow_up = ask("conversational-follow-up-1", "And now?")
    measured = cited_metric(follow_up, "memory", "memory usage")
    require(follow_up["question"] == "And now?" and follow_up["used_previous_exchange"]
            and follow_up["findings"][0]["provenance"] == {"kind": "current"}
            and observed(measured) > observed(preceding),
            "the follow-up did not use only a fresh observation of its retained subject")
    comparison = ask("conversational-comparison", "Compare with the previous reading.")
    compared = cited_metric(comparison, "memory", "memory usage", previous=measured)
    require(comparison["used_previous_exchange"] and observed(compared) > observed(measured),
            "the explicit comparison did not obtain a new observation")
    history_started = datetime.now(timezone.utc)
    recorded = ask("recorded-index", "Is actor search ready since yesterday?")
    historical = [finding for finding in recorded["findings"]
                  if finding.get("provenance", {}).get("kind") == "historical"]
    require(historical and all(finding["source"] == {"kind": "readiness", "id": "actor_search"}
                               and finding["provenance"]["has_gaps"]
                               and finding["provenance"]["sequence"] > 0
                               and observed(finding) < history_started
                               for finding in historical),
            "local history lost its original observation times or coverage")
    resources = ask("resources", "what is the current resource consumption in workstation?")
    require(resources["state"] == "answered"
            and {part["source"]["id"] for part in resources["findings"]} == {"cpu", "memory", "disk"}
            and len(resources["findings"]) == 3
            and all(part["source"]["kind"] == "host_metric" and part.get("measurement")
                    for part in resources["findings"]),
            "resource summary did not cite exact CPU, memory and disk observations")
    help_turn = ask("help", "What can you help with?", mode="dialogue")
    require(help_turn.get("conversation") == "help" and not help_turn["findings"],
            "the assistant did not explain how to start a task")
    general = settled_turn(
        request, context, "general-knowledge", "Who is Obama?", mode="dialogue",
        source={"kind": "job", "id": "missing-stale-job-attachment"},
    )
    require(not general["findings"] and "obama" in general["reply"].casefold(),
            "the stale job attachment overrode the general question")

    history = request("history")
    require(1 < len(history) <= 16 and history[0] == general and jobs in history
            and all(turn["state"] in TERMINAL and not turn.get("provisional_reply") for turn in history),
            "Embedded history did not retain the current and earlier settled exchanges")

    require(model() == active, "Ordinary turns replaced or unloaded the resident model")
    started = time.monotonic()
    stop_model(request, registration, model, current)
    unload_ms = round((time.monotonic() - started) * 1000, 1)
    require(request("latest") is None, "Off retained latest question and answer")
    require(request("history") == [], "Off retained earlier questions or answers")
    query = {"turn_id": general["turn_id"], "after": 0, "wait_seconds": 0}
    request("events", query=query, expected=404)

    # Check a typed clarification after Off clears history and opens a fresh generation.
    reset = request("settings", {"context": context, "expected_revision": request("settings")["revision"],
                                 "enabled": True})
    ready = ready_model(request, "gpt2-small", updated=reset)
    when = ask("time-clarification", "Is actor search ready since last week?", mode="dialogue")
    require(when["reply"].endswith("?") and "time" in when["reply"].casefold(),
            "the generator did not ask for the ambiguous time range")
    general_with_readiness = settled_turn(
        request, context, "general-with-readiness", "Who is Obama?", mode="dialogue",
        source={"kind": "readiness", "id": "registration"},
    )
    require("obama" in general_with_readiness["reply"].casefold(),
            "the stale readiness attachment overrode the general question")
    mixed = ask("general-with-memory", "What is the current memory usage, and what is RAM?")
    require(mixed["findings"][0]["source"] == {"kind": "host_metric", "id": "memory"},
            "the general explanation lost its current memory observation")
    inbox = settled_turn(
        request, context, "general-with-inbox", NOTIFICATION_QUESTION, mode="dialogue",
        inbox_notifications=NOTIFICATION_GROUPS,
    )
    require(inbox["reply"] == NOTIFICATION_REPLY,
            "the generator changed the reported Inbox priority, severity, or counts")
    arithmetic = ask("arithmetic", "what is 5 * 5?", mode="dialogue")
    require("5 * 5 = 25." in arithmetic["thinking_trace"]["text"],
            "arithmetic Thinking did not preserve the verified calculation")
    require(arithmetic["reply"] == "The answer is 25.",
            "arithmetic Writing did not return the exact answer")
    stop_model(request, registration, model, ready)

    return {"model_warm_ms": ready_ms, "admission_ms": admission_ms, "first_cited_finding_ms": first_finding_ms,
            "completion_ms": completed_ms, "unload_ms": unload_ms,
            "model_pid_count": len(active), "warm_model_rss_bytes": worker_rss_bytes,
            "model_context": model_context,
            "fresh_observation": True, "terminal_events": terminal_events, "terminal_state": snapshot["state"],
            "grounded_readiness": True, "unresolved_status_checks": True, "passed_status_checks": True,
            "live_metrics": True, "general_knowledge": True,
            "resource_snapshot": True, "greeting": True, "conversational_follow_ups": True,
            "local_observation_history": True, "ordered_turn_stages": True,
            "generated_time_clarification": True,
            "general_with_workstation_context": True, "notification_context": True,
            "generated_dialogue": True, "arithmetic_two_pass": True, "startup_stages": sorted(stages),
            "default_model_target": current["model_target"], "worker_reused": True,
            "local_dialogue_rss_bytes": dialogue_rss_bytes,
            "frozen_samples": readings}


def embedded_tree(parent, *, worker_path=None):
    rows = subprocess.check_output(["ps", "-ww", "-axo", "pid=,ppid=,args="], text=True, timeout=10)
    descendants = {}
    processes = []
    for row in rows.splitlines():
        pid, ppid, command = row.split(maxsplit=2)
        pid = int(pid)
        descendants.setdefault(int(ppid), []).append(pid)
        processes.append((pid, command))

    # Walk the snapshot once, but preserve ps order for the worker list.
    members = {parent}
    pending = [parent]
    while pending:
        for pid in descendants.get(pending.pop(), ()):
            if pid not in members:
                members.add(pid)
                pending.append(pid)

    children = []
    worker_name = Path(pack.WORKER).name
    for pid, command in processes:
        if pid in members:
            program = Path(command.split(" --model-dir ", 1)[0])
            if (program == worker_path if worker_path is not None else program.name == worker_name):
                children.append(pid)
    for pid in {parent, *children}:
        embedded.check_zero_bound_sockets(pid)
    return children


def sample_smaps_rollup(proc, phase_usage):
    try:
        rollup = (proc / "smaps_rollup").read_text()
    except OSError:
        return
    sample = {
        f"{name.lower()}_bytes": int(kib) * 1024
        for name, kib in re.findall(r"^([A-Za-z_]+):[ \t]+(\d+) kB$", rollup, re.M)
        if name in SMAPS_ROLLUP_FIELDS
    }
    previous = phase_usage.get("smaps_rollup_peak_sample", {})
    if sample.get("rss_bytes", 0) > previous.get("rss_bytes", 0):
        phase_usage["smaps_rollup_peak_sample"] = {**sample, "stage_sample": phase_usage["samples"]}


def retain_timing(aggregate, elapsed):
    aggregate["count"] = aggregate.get("count", 0) + 1
    aggregate["total"] = aggregate.get("total", 0) + elapsed
    aggregate["max"] = max(aggregate.get("max", 0), elapsed)


def sanitized_shutdown_ack(raw):
    if not isinstance(raw, dict):
        return None
    ack = {}
    if type(raw.get("checkpointed")) is bool:
        ack["checkpointed"] = raw["checkpointed"]
    leases = raw.get("relinquished_leases")
    if type(leases) is int and 0 <= leases < 2**64:
        ack["relinquished_leases"] = leases
    return ack or None


def post_ack_wait_summary(proc):
    def read(path, limit):
        try:
            with path.open(encoding="ascii", errors="replace") as stream:
                return stream.read(limit)
        except OSError:
            return ""

    def wait_channel(path):
        symbol = read(path, 64).strip()
        if symbol in SHUTDOWN_WAIT_CHANNELS:
            return symbol
        return "unspecified" if symbol in {"", "0"} else "other"

    status = read(proc / "status", 8192)
    state = re.search(r"^State:[ \t]+([RSDZTtXxIKWP])(?=[ \t]|$)", status, re.M)
    summary = {"main_wait_channel": wait_channel(proc / "wchan"), "task_wait_channels": {}}
    if state:
        summary["state"] = state[1]
    for name, key in (("Threads", "reported_threads"), ("VmRSS", "rss_kib")):
        value = re.search(rf"^{name}:[ \t]+([0-9]{{1,12}})(?: kB)?$", status, re.M)
        if value:
            summary[key] = int(value[1])
    try:
        with os.scandir(proc / "task") as tasks:
            entries = list(islice(tasks, SHUTDOWN_TASK_LIMIT + 1))
    except OSError:
        summary["task_snapshot_available"] = False
        return summary

    summary["task_snapshot_available"] = True
    summary["task_snapshot_truncated"] = len(entries) > SHUTDOWN_TASK_LIMIT
    counts = summary["task_wait_channels"]
    for entry in entries[:SHUTDOWN_TASK_LIMIT]:
        channel = wait_channel(Path(entry.path) / "wchan")
        counts[channel] = counts.get(channel, 0) + 1
    summary["sampled_tasks"] = sum(counts.values())
    return summary


class CatalogIpcSession(embedded.LocalIpcSession):
    def __init__(self, binary, state, evidence):
        self.evidence = evidence
        self.started = time.monotonic()
        self.index_batch_timings = {}
        self.index_pressure_transitions = {}
        self.index_merge_plans = {}
        self.seed_batch_timings = {}
        self.seed_phase_timings = {}
        self.shutdown_phases = {}
        self.rocksdb_shutdown_phases = {}
        super().__init__(binary, state, client_name="fleetworks-catalog-smoke",
                         log_filter="warn,surrealdb::core::kvs::rocksdb=info,"
                                    "argos_api_host::actor_index_worker=info,fleetworks_search_index::engine=info,"
                                    "argos_osint_core::storage::actor_catalog=debug,argos_api_host::setup_jobs=debug,"
                                    "argos_api_host::local_ipc::embedded=debug")

    def _record_index_batch(self, event):
        matches = INDEX_BATCH_FIELD.findall(event)
        fields = {name: int(value) for name, value in matches}
        if len(matches) != 4 or len(fields) != 4:
            return
        stage = self.evidence["stage"]
        timings = self.index_batch_timings.setdefault(stage, {"batches": 0, "mutations": 0})
        timings["batches"] += 1
        timings["mutations"] += fields["mutations"]
        for name in INDEX_BATCH_DURATIONS:
            elapsed = fields[name]
            aggregate = timings.setdefault(name, {"total": 0, "max": 0})
            aggregate["total"] += elapsed
            aggregate["max"] = max(aggregate["max"], elapsed)

    def _retain_event(self, stages, fields):
        stage = stages.setdefault(self.evidence["stage"], {"count": 0, "first": []})
        sample = {**fields, "elapsed_ms": round((time.monotonic() - self.started) * 1000)}
        stage["count"] += 1
        if len(stage["first"]) < CATALOG_EVENT_MILESTONES:
            stage["first"].append(sample)
        stage["latest"] = sample
        return stage

    def _record_index_event(self, text):
        if "embedded_actor_index_" not in text:
            return False
        event = ANSI.sub("", text)
        code = INDEX_EVENT.search(event)
        if code is None:
            return False
        kind = code[1]
        if kind == "batch_elapsed":
            self._record_index_batch(event)
        elif kind == "pressure_transition":
            paused = INDEX_PRESSURE_PAUSED.findall(event)
            reasons = INDEX_PRESSURE_REASON.findall(event)
            bytes_read = INDEX_PRESSURE_FIELD.findall(event)
            fields = {name: int(value) for name, value in bytes_read}
            if (len(paused) == 1 and len(reasons) == 1 and reasons[0] in INDEX_PRESSURE_REASONS
                    and len(bytes_read) == len(fields) == 2 and all(value < 2**64 for value in fields.values())):
                self._retain_event(self.index_pressure_transitions, {
                    "paused": paused[0] == "true", "reason": reasons[0], **fields,
                })
        else:
            matches = INDEX_MERGE_FIELD.findall(event)
            fields = {name: int(value) for name, value in matches}
            if len(matches) == len(fields) == 2:
                stage = self._retain_event(self.index_merge_plans, fields)
                for name, value in fields.items():
                    total = f"total_{name}"
                    stage[total] = stage.get(total, 0) + value
        return True

    def _record_seed_or_shutdown_event(self, text):
        if "embedded_actor_seed_" not in text and "embedded_backend_shutdown_phase" not in text:
            return False
        event = ANSI.sub("", text)
        code = SEED_EVENT.search(event)
        if code is None:
            return False
        if code[1] == "actor_seed_batch_elapsed":
            matches = SEED_BATCH_FIELD.findall(event)
            fields = {name: int(value) for name, value in matches}
            if (len(matches) == len(fields) == 10 and all(value < 2**64 for value in fields.values())
                    and 0 < fields["rows"] <= 128 and fields["rows"] <= fields["checkpoint"] <= CATALOG_ROWS):
                timings = self.seed_batch_timings
                timings["latest_checkpoint"] = fields.pop("checkpoint")
                for name, value in fields.items():
                    retain_timing(timings.setdefault(name, {}), value)
            return True
        phases = CATALOG_PHASE.findall(event)
        if len(phases) != 1:
            return True
        phase, = phases
        if code[1] == "actor_seed_phase_elapsed":
            elapsed = SEED_PHASE_ELAPSED.findall(event)
            if phase in SEED_PHASES and len(elapsed) == 1 and int(elapsed[0]) < 2**64:
                retain_timing(self.seed_phase_timings.setdefault(phase, {}), int(elapsed[0]))
        elif phase in SHUTDOWN_PHASES:
            self._retain_event(self.shutdown_phases, {"phase": phase})
        return True

    def _record_rocksdb_shutdown_event(self, text):
        if "in-flight compactions to drain" not in text and "Cancelling background work" not in text:
            return False
        match = ROCKSDB_SHUTDOWN_INFO.search(ANSI.sub("", text))
        if match is None:
            return False
        if match[1] is None:
            fields = {"phase": "cancelling_background_work"}
        else:
            fields = {"phase": "compaction_drain", "timeout_seconds": int(match[1])}
        self._retain_event(self.rocksdb_shutdown_phases, fields)
        return True

    def _drain_stderr(self):
        captured = 0
        while True:
            try:
                line = self.proc.stderr.readline()
            except (OSError, ValueError):
                return
            if not line:
                return
            text = line.decode("utf-8", errors="replace").rstrip("\n")
            if (self._record_index_event(text) or self._record_seed_or_shutdown_event(text)
                    or self._record_rocksdb_shutdown_event(text)):
                continue
            captured += len(text)
            if captured <= embedded.MAX_STDERR_TAIL_BYTES * 8:
                self._stderr_tail.append(text[:512])

    def close_unconditionally(self):
        if self.proc.poll() is not None:
            self._stderr_thread.join(timeout=2)
        super().close_unconditionally()
        self._stderr_thread.join(timeout=2)


def sample_catalog_resources(session, state, evidence, stop):
    proc = Path(f"/proc/{session.proc.pid}")
    while session.proc.poll() is None:
        phase = evidence["stage"]
        try:
            status = (proc / "status").read_text()
            disk_free = shutil.disk_usage(state).free
        except OSError:
            break
        if "embedded_actor_index_seed_deferred" not in evidence and re.search(
            r"\bembedded_actor_index_seed_deferred\b", session.stderr_excerpt()
        ):
            evidence["embedded_actor_index_seed_deferred"] = {"observed_stage": phase}
        if phase == "actor_seed" and evidence.get("actor_seed", {}).get("recovery_observed"):
            phase = "actor_seed_recovery"
        usage = {
            name: int(kib) * 1024
            for name, kib in re.findall(r"^(VmRSS|VmHWM|RssAnon|RssFile):\s+(\d+) kB$", status, re.M)
        }
        evidence.setdefault("baseline_disk_free_bytes", disk_free)
        if "VmRSS" in usage:
            evidence.setdefault("baseline_rss_bytes", usage["VmRSS"])
            evidence["peak_sampled_rss_bytes"] = max(evidence.get("peak_sampled_rss_bytes", 0), usage["VmRSS"])
        evidence["min_disk_free_bytes"] = min(evidence.get("min_disk_free_bytes", disk_free), disk_free)
        phase_usage = evidence["resources_by_stage"].setdefault(phase, {"samples": 0})
        phase_usage["samples"] += 1
        phase_usage["min_disk_free_bytes"] = min(phase_usage.get("min_disk_free_bytes", disk_free), disk_free)
        if "VmRSS" in usage:
            rss = usage["VmRSS"]
            phase_usage["min_sampled_rss_bytes"] = min(phase_usage.get("min_sampled_rss_bytes", rss), rss)
            phase_usage["last_sampled_rss_bytes"] = rss
        for field, name in (("peak_sampled_rss_bytes", "VmRSS"), ("peak_sampled_anon_bytes", "RssAnon"),
                            ("peak_sampled_file_bytes", "RssFile"), ("kernel_rss_high_water_bytes", "VmHWM")):
            if name in usage:
                phase_usage[field] = max(phase_usage.get(field, 0), usage[name])
        # Read the kernel aggregate every ten samples. Retain only numeric fields from one sample.
        if phase_usage["samples"] % 10 == 1:
            sample_smaps_rollup(proc, phase_usage)
        if stop.wait(1):
            break


def persisted_rocksdb_options(state):
    files = list((state / "surreal").rglob("OPTIONS-*"))
    require(files, "Embedded RocksDB did not persist an OPTIONS file")
    options = {}
    source = max(files, key=lambda path: path.name).read_text()
    for key, value in re.findall(r"^[ \t]*([a-z_]+)=(\d+)[ \t]*$", source, re.M):
        if key in ROCKSDB_OPTIONS:
            require(key not in options or options[key] == int(value), "RocksDB options disagree across column families")
            options[key] = int(value)
    return options


def staged_files(directory):
    files = {}
    for path in directory.iterdir():
        try:
            metadata = path.lstat()
        except FileNotFoundError:
            # Publication can unlink the old name during a sample.
            continue
        if stat.S_ISREG(metadata.st_mode):
            files[path.name] = ((metadata.st_dev, metadata.st_ino), metadata.st_size)
    return files


def finish_bundled_stage(call, upload_id, staging, size, evidence):
    before = staged_files(staging)
    require(len(before) == 1, "bundled upload did not stage one private file")
    name, (inode, received_bytes) = next(iter(before.items()))
    # The last acknowledged chunk can still be buffered before Finish flushes it.
    require(name.endswith(".part") and 0 <= received_bytes <= size,
            "private upload file differs from its size pin")

    done = threading.Event()
    peak = received_bytes
    samples = 0
    sampling_error = None

    def sample():
        nonlocal peak, samples, sampling_error
        try:
            while not done.wait(0.005):
                sizes = dict(staged_files(staging).values())
                peak = max(peak, sum(sizes.values()))
                samples += 1
        except OSError as error:
            sampling_error = error

    sampler = threading.Thread(target=sample, daemon=True)
    sampler.start()
    started = time.monotonic()
    try:
        upload = call("dataset_upload_finish", {"upload_id": upload_id})
    finally:
        elapsed_ms = round((time.monotonic() - started) * 1000)
        done.set()
        sampler.join()
        evidence.update(peak_sampled_distinct_inode_bytes=peak, publication_samples=samples,
                        validation_publish_ms=elapsed_ms)
    if sampling_error is not None:
        raise sampling_error
    published = f'{upload["dataset"]["id"]}.csv'
    require(staged_files(staging) == {published: (inode, size)},
            "bundled publication did not preserve the private upload inode")
    peak = max(peak, size)
    evidence["peak_sampled_distinct_inode_bytes"] = peak
    require(peak == size, "bundled validation staged more than one copy of the dataset")
    evidence["same_inode_published"] = True
    return upload


def stage_bundled_csv(call, transfer, directory, kind, pin, rows, *, staging, evidence):
    path = directory / pin["filename"]
    require(path.stat().st_size == pin["size_bytes"], "bundled dataset byte count changed")
    ticket = call("dataset_upload_start", {
        "kind": kind, "sha256": pin["sha256"], "size_bytes": pin["size_bytes"],
    })
    upload_id = ticket["upload_path"].rstrip("/").rsplit("/", 1)[-1]
    started = time.monotonic()
    with path.open("rb") as file:
        offset, control_ms = transfer(file, upload_id)
    require(offset == pin["size_bytes"] and control_ms is not None,
            "bundled binary upload or concurrent control request was incomplete")
    evidence.update(transfer_bytes=offset, transfer_ms=round((time.monotonic() - started) * 1000),
                    concurrent_readiness_ms=control_ms)
    upload = finish_bundled_stage(call, upload_id, staging, pin["size_bytes"], evidence)
    dataset = upload["dataset"]
    require(upload["row_count"] == rows and dataset["size_bytes"] == pin["size_bytes"]
            and dataset["sha256"] == pin["sha256"]
            and pack.sha256(staging / f'{dataset["id"]}.csv') == pin["sha256"],
            "backend validation did not match the bundled digest and row count")
    evidence.update(sha256=dataset["sha256"], validated_rows=upload["row_count"])
    return dataset


def exercise_bundled_catalog(session, state, app, evidence, *, stage_only):
    phase_started = time.monotonic()

    def next_stage(stage):
        nonlocal phase_started
        now = time.monotonic()
        evidence["elapsed_by_stage_ms"][evidence["stage"]] = round((now - phase_started) * 1000)
        evidence["stage"] = stage
        phase_started = now

    def shutdown():
        next_stage("shutdown")
        embedded.check_zero_bound_sockets(session.proc.pid)
        ack, exit_code = session.shutdown("bundled_catalog_smoke_complete")
        evidence["shutdown_ack"] = sanitized_shutdown_ack(ack)
        evidence["shutdown_exit_code"] = exit_code
        require(evidence["shutdown_ack"] is not None and evidence["shutdown_ack"].get("checkpointed") is True,
                "bundled catalog companion did not acknowledge a checkpointed shutdown")
        require(exit_code == 0, "bundled catalog companion did not shut down cleanly")
        next_stage("complete")

    require(session.hello()["compatible"], "packaged companion rejected the fixture protocol")
    evidence["transport_attestation"] = session.transport_attestation
    embedded.check_zero_bound_sockets(session.proc.pid)
    evidence["rocksdb_options"] = persisted_rocksdb_options(state)

    def block_cache_capacities():
        log = ANSI.sub("", session.stderr_excerpt())
        return {int(capacity) for capacity in re.findall(r"\bMemory manager: block cache size: (\d+)B\b", log)}

    capacities = until(block_cache_capacities, bool, "RocksDB startup omitted its block cache capacity", timeout=5)
    evidence["rocksdb_block_cache_bytes"] = sorted(capacities)
    require(evidence["rocksdb_options"] == ROCKSDB_OPTIONS, "persisted RocksDB options differ from the Embedded profile")
    require(capacities == {ROCKSDB_BLOCK_CACHE_BYTES}, "RocksDB startup did not report the bounded block cache")
    ensured, _ = session.request_json({"op": "registration_ensure", "args": {
        "request_id": "bundled-catalog-registration", "workstation_ip": None,
        "installation_marker": secrets.token_hex(32),
    }})
    response, _ = session.request_json({"op": "registration_context", "args": {
        "registration_id": ensured["registration_id"], "expected_revision": ensured["revision"],
    }})
    registration = response["context"]
    mutation_context = {**authorize(registration), "expected_configuration_revision": 0}

    def call(operation, args=None, *, allow_non_json=False, diagnostic=None):
        request = {"op": operation}
        if args is not None:
            request["args"] = args
        outcome, _ = session.request(request, registration=registration)
        data = outcome["data"]
        if outcome["outcome"] != "ok":
            if diagnostic is not None:
                evidence[diagnostic] = data.get("status")
                return None
            evidence["rpc_error"] = {"operation": operation, "status": data.get("status")}
            if (operation == "reindex_actors" and data.get("status") == 422
                    and data.get("message", "").startswith("Actor index status is still checking or catching up.")):
                evidence["actor_index_admission_waits"] = evidence.get("actor_index_admission_waits", 0) + 1
                return None
            raise ValueError("bundled catalog IPC operation failed")
        require(allow_non_json or data["payload"] in ("json", "dataset_upload"), "unexpected catalog IPC payload")
        return data.get("value")

    def check(check_id):
        checks = call("workstation_readiness")["checks"]
        return next(item for item in checks if item["id"] == check_id)

    def jobs():
        return call("jobs_list", {"sort": "newest"})["rows"]

    def seed_checkpoint(job_id, dataset, *, terminal):
        diagnostic = None if terminal else "checkpoint_rpc_status"
        detail = call("job_detail", {"id": job_id}, diagnostic=diagnostic)
        if detail is None or not detail["private_details_available"]:
            return None
        committed = detail["maintenance_result"]
        if (not committed or committed["operation"] != "actor_seed"
                or committed.get("dataset_sha256") != dataset["sha256"]):
            return None
        processed, total = committed.get("processed"), committed.get("total")
        if type(processed) is not int or total != CATALOG_ROWS or not 0 <= processed <= total:
            return None
        evidence.pop("checkpoint_rpc_status", None)
        return {
            "committed_rows": processed, "committed_total": total,
            "database_seeded": committed["database_seeded"],
            "checkpoint_observed_elapsed_ms": round((time.monotonic() - phase_started) * 1000),
        }

    def await_job(receipt, operation):
        job_id = receipt["job_id"]
        require(job_id and not receipt["already_completed"], "fresh catalog job was not durably accepted")
        checkpoint = {}
        recovery_observed = False
        next_checkpoint = 0
        max_reported_rows = 0
        while True:
            row = next((row for row in jobs() if row["id"] == job_id and row["operation"] == operation), None)
            if row is not None:
                state = row["state"]
                # Never retain job IDs, arbitrary error messages, titles or row payloads.
                observed = {
                    "state": state if state in TERMINAL_JOB_STATES | ACTIVE_JOB_STATES else "other",
                    "reported_rows": row.get("progress_done"), "expected_rows": row.get("progress_total"),
                }
                terminal = state in TERMINAL_JOB_STATES
                if row.get("error_summary") in SAFE_CATALOG_FAILURES:
                    observed["reason"] = row["error_summary"]
                    reasons = evidence.setdefault("job_reasons_seen", [])
                    if observed["reason"] not in reasons:
                        reasons.append(observed["reason"])
                if operation == "actor_seed":
                    max_reported_rows = max(max_reported_rows, observed["reported_rows"] or 0)
                    recovery_observed = (
                        recovery_observed or bool(observed.get("reason"))
                        or state in {"retry_scheduled", "waiting", "reconciling"}
                    )
                    observed.update(checkpoint, max_reported_rows=max_reported_rows, recovery_observed=recovery_observed)
                    progress = evidence.setdefault("actor_seed_progress", {})
                    samples = progress.setdefault("during_recovery" if recovery_observed else "initial", [])
                    rows = observed["reported_rows"]
                    if (type(rows) is int and len(samples) < CATALOG_PROGRESS_MILESTONES
                            and (not samples or rows > samples[-1]["reported_rows"])):
                        samples.append({
                            "reported_rows": rows, "elapsed_ms": round((time.monotonic() - phase_started) * 1000),
                        })
                evidence[operation] = observed
                now = time.monotonic()
                if operation == "actor_seed" and (terminal or (recovery_observed and now >= next_checkpoint)):
                    latest = seed_checkpoint(job_id, receipt["dataset"], terminal=terminal)
                    next_checkpoint = now + CHECKPOINT_POLL_SECONDS
                    if latest is not None:
                        checkpoint = latest
                        observed.update(checkpoint)
                        samples = evidence["actor_seed_progress"].setdefault("committed_checkpoints", [])
                        rows = checkpoint["committed_rows"]
                        if (len(samples) < CATALOG_PROGRESS_MILESTONES
                                and (not samples or rows != samples[-1]["committed_rows"])):
                            samples.append({
                                "committed_rows": rows, "elapsed_ms": checkpoint["checkpoint_observed_elapsed_ms"],
                            })
                if terminal:
                    return observed
            time.sleep(2)

    pins = json.loads((ROOT / "datasets/native-defaults.json").read_text())["datasets"]
    directory = app / "share/fleetworks/resources/datasets"
    require(check("actor_catalog")["state"] != "ready", "fresh catalog reported ready without a seed")
    next_stage("actor_csv_validation")
    evidence["actor_staging"] = {}
    def transfer(file, upload_id):
        return session.upload_dataset_bytes(file, upload_id, registration)

    dataset = stage_bundled_csv(call, transfer, directory, "actor_catalog", pins["actor_catalog"], CATALOG_ROWS,
                                staging=state / "staged-datasets", evidence=evidence["actor_staging"])
    evidence["actor_validated_rows"] = CATALOG_ROWS
    require(check("actor_catalog")["state"] != "ready", "staged catalog reported ready without a seed")
    if stage_only:
        shutdown()
        return

    next_stage("actor_seed")
    receipt = call("seed_actors", {
        "request_id": "bundled-catalog-seed", "context": mutation_context, "dataset": dataset,
    })
    seed = await_job(receipt, "actor_seed")
    evidence["actor_catalog_ready"] = check("actor_catalog")["state"] == "ready"
    require(seed["state"] == "completed" and seed.get("database_seeded") is True
            and seed.get("committed_rows") == seed.get("committed_total") == CATALOG_ROWS,
            "full bundled actor seed did not complete")
    if not evidence["actor_catalog_ready"]:
        until(lambda: check("actor_catalog"), lambda value: value["state"] == "ready",
              "completed actor catalog was not ready", timeout=30)
        evidence["actor_catalog_ready"] = True

    # The final catalog row proves that the serving index covers the tail of the import.
    source_id = "ucdp:999"
    actor_id = "catalog-actor-" + hashlib.sha256(source_id.encode()).hexdigest()[:24]
    query = {"query": "Chakosi", "mode": "discovery", "limit": 10}

    def retain_index_observation(kind, snapshot):
        progress = evidence.setdefault("actor_index_progress", {})
        series = progress.setdefault(kind, {"milestones": []})
        entry = {
            "stage": evidence["stage"], "elapsed_ms": round((time.monotonic() - phase_started) * 1000),
            "observation": snapshot,
        }
        previous = series.get("latest", {}).get("observation")
        if snapshot != previous and len(series["milestones"]) < CATALOG_PROGRESS_MILESTONES:
            series["milestones"].append(entry)
        series["latest"] = entry
        return progress

    def retain_index_checkpoint(response):
        index = response["index"]
        snapshot = {"state": index["state"] if index["state"] in SAFE_INDEX_STATES else "other"}
        for key in ("committed_checkpoint", "visible_checkpoint", "pending_work"):
            value = index.get(key)
            if type(value) is int and value >= 0:
                snapshot[key] = value
        progress = retain_index_observation("checkpoints", snapshot)
        visible = snapshot.get("visible_checkpoint")
        if visible is not None:
            progress["max_visible_checkpoint"] = max(progress.get("max_visible_checkpoint", 0), visible)

    next_stage("actor_index_catch_up")
    next_index_probe = 0

    def serving_index_ready():
        nonlocal next_index_probe
        observation = check("actor_search")
        state = observation["state"]
        reason = observation.get("reason_code")
        snapshot = {"state": state if state in SAFE_INDEX_STATES else "other"}
        if reason in SAFE_INDEX_REASONS:
            evidence["actor_search_readiness"] = reason
            snapshot["reason"] = reason
        retain_index_observation("readiness", snapshot)
        ready = state == "ready" and reason == "index_reader_visible"
        now = time.monotonic()
        if not ready and now >= next_index_probe:
            # The aggregate readiness response omits index counters. Sample the public search view.
            next_index_probe = now + INDEX_PROGRESS_POLL_SECONDS
            response = call("actors_search", {**query, "limit": 1}, diagnostic="actor_index_probe_rpc_status")
            if response is not None:
                evidence.pop("actor_index_probe_rpc_status", None)
                retain_index_checkpoint(response)
        return ready

    # The Embedded source drains automatically. The shared catalog watchdog still bounds this wait.
    until(serving_index_ready, bool, "initial actor index outbox did not become reader-visible",
          timeout=CATALOG_TIMEOUT_SECONDS, interval=2)

    next_stage("actor_index_admission")
    receipt = until(lambda: call("reindex_actors", {
        "request_id": "bundled-catalog-reindex", "context": mutation_context,
    }), bool, "packaged actor index could not be accepted", timeout=120)
    evidence.pop("rpc_error", None)
    require(receipt["already_completed"] and not receipt["job_id"]
            and not any(row["operation"] == "actor_reindex" for row in jobs()),
            "reader-visible initial index queued a redundant rebuild")
    evidence["actor_reindex"] = {"state": "already_completed"}

    next_stage("actor_search")

    def exact_actor_visible(response):
        index = response["index"]
        return index["state"] == "ready" and any(
            hit["actor_id"] == actor_id and hit["label"] == query["query"]
            and hit["index_generation"] == index["generation"] for hit in response["rows"]
        )

    search = until(lambda: call("actors_search", query), exact_actor_visible,
                   "bundled catalog tail actor was not reader-visible", timeout=180)
    index = search["index"]
    require(index["generation"] and index["visible_checkpoint"], "ready index lacks a visible serving generation")
    retain_index_checkpoint(search)
    evidence["actor_search"] = {"source_id": source_id, "visible_checkpoint": index["visible_checkpoint"]}

    next_stage("verify_retired_classifier_maintenance")
    readiness = call("workstation_readiness")
    require(not any(action["id"] == "train_classifier" and action["allowed"]
                    for probe in readiness["checks"] for action in probe.get("actions", [])),
            "the companion advertised a retired Natural training operation")
    require(not any(row["operation"] == "classifier_train" for row in jobs()),
            "a retired Natural training operation was accepted")

    shutdown()


def packaged_catalog_smoke(binary, app, state, *, stage_only):
    evidence = {"status": "failed", "stage": "startup", "resources_by_stage": {}, "elapsed_by_stage_ms": {}}
    evidence["scope"] = "stage_only" if stage_only else "full_catalog"
    require([name for _, name in socket.if_nameindex()] == ["lo"], "bundled catalog smoke needs an offline namespace")
    state.mkdir(mode=0o700)
    started = time.monotonic()
    stop = threading.Event()
    session = CatalogIpcSession(binary, state, evidence)

    def expire():
        if session.proc.poll() is None:
            evidence["timed_out"] = True
            session.proc.kill()

    timeout = threading.Timer(CATALOG_STAGE_TIMEOUT_SECONDS if stage_only else CATALOG_TIMEOUT_SECONDS, expire)
    timeout.daemon = True
    timeout.start()
    sampler = threading.Thread(target=sample_catalog_resources, args=(session, state, evidence, stop), daemon=True)
    sampler.start()
    failure_type = None
    try:
        exercise_bundled_catalog(session, state, app, evidence, stage_only=stage_only)
        if not stage_only:
            require(evidence.get("peak_sampled_rss_bytes", 0) > 0
                    and evidence["resources_by_stage"].get("actor_seed", {}).get("samples", 0) > 0,
                    "bundled catalog smoke did not collect seed resource observations")
        evidence["status"] = "passed"
    except (OSError, ValueError, KeyError, StopIteration, subprocess.SubprocessError) as error:
        failure_type = type(error).__name__
        if (evidence["stage"] == "shutdown" and isinstance(error, subprocess.TimeoutExpired)
                and sanitized_shutdown_ack(session.last_shutdown_ack) is not None and session.proc.poll() is None):
            evidence["shutdown_wait_snapshot"] = post_ack_wait_summary(Path(f"/proc/{session.proc.pid}"))
    finally:
        timeout.cancel()
        timeout.join(timeout=1)
        stop.set()
        sampler.join(timeout=5)
        session.close_unconditionally()
    if session.index_batch_timings:
        evidence["actor_index_batch_timings"] = session.index_batch_timings
    if session.index_pressure_transitions:
        evidence["actor_index_pressure_transitions"] = session.index_pressure_transitions
    if session.index_merge_plans:
        evidence["actor_index_merge_plans"] = session.index_merge_plans
    if session.seed_batch_timings:
        evidence["actor_seed_batch_timings"] = session.seed_batch_timings
    if session.seed_phase_timings:
        evidence["actor_seed_phase_timings"] = session.seed_phase_timings
    if session.shutdown_phases:
        evidence["backend_shutdown_phases"] = session.shutdown_phases
    if session.rocksdb_shutdown_phases:
        evidence["rocksdb_shutdown_phases"] = session.rocksdb_shutdown_phases
    last_ack = sanitized_shutdown_ack(getattr(session, "last_shutdown_ack", None))
    if last_ack is not None:
        evidence["shutdown_ack"] = last_ack
    if "min_disk_free_bytes" in evidence:
        evidence["peak_disk_headroom_drop_bytes"] = evidence["baseline_disk_free_bytes"] - evidence["min_disk_free_bytes"]
    evidence["elapsed_ms"] = round((time.monotonic() - started) * 1000)
    if evidence.get("timed_out"):
        evidence["status"] = "failed"
        evidence["failure_reason"] = "catalog_watchdog_deadline"
        failure_type = "TimeoutError"
    elif evidence["stage"] == "shutdown" and failure_type == "TimeoutExpired" and last_ack:
        evidence["failure_reason"] = "catalog_teardown_timeout"
    if evidence["status"] == "failed":
        evidence["failure_type"] = failure_type
        evidence["elapsed_by_stage_ms"][evidence["stage"]] = max(
            0, evidence["elapsed_ms"] - sum(evidence["elapsed_by_stage_ms"].values()),
        )
        print(f"Offline bundled catalog smoke failed during {evidence['stage']} ({failure_type})", file=sys.stderr)
    return evidence


def run_catalog(args):
    require(os.geteuid() == os.getuid() != 0 and os.getegid() == os.getgid(),
            "bundled catalog smoke requires the unprivileged runner account")
    require([name for _, name in socket.if_nameindex()] == ["lo"], "bundled catalog smoke needs an offline namespace")
    require(re.fullmatch(r"[0-9a-f]{40}", args.revision), "catalog package requires the exact source revision")
    app = args.app.resolve()
    binary = embedded.resolve_companion_binary(app=app)
    manifest = json.loads((app / "share/fleetworks/fleetworks-manifest.json").read_text())
    require(manifest["platform"] == "linux" and manifest["target"] == "x86_64-unknown-linux-gnu"
            and manifest["profile"] == "debug" and manifest["dirty"] is False
            and manifest["revision"] == args.revision and str(manifest["run_id"]) == args.run_id
            and str(manifest["run_attempt"]) == args.run_attempt, "catalog package provenance does not match this run")
    companion_sha = pack.sha256(binary)
    require(companion_sha == manifest["companion"]["sha256"], "catalog companion checksum differs from its manifest")
    with tempfile.TemporaryDirectory(prefix="fleetworks-bundled-catalog-") as temporary:
        result = packaged_catalog_smoke(binary, app, Path(temporary) / "state", stage_only=args.stage_only)
    return {
        "runtime": result.get("transport_attestation", {}).get("transport"),
        "target": manifest["target"], "source_sha": args.revision,
        "run_id": args.run_id, "run_attempt": args.run_attempt, "companion_sha256": companion_sha,
        "bundled_catalog": result,
    }


@contextmanager
def embedded_qa_session(binary, state, *, reject_model_target=False, qa_memory_mib=FIXTURE_MODEL_MEMORY_MIB,
                        isolated_root=None, inference_profile=None, pack_override=None, installation_marker=None,
                        log_filter=None, shutdown_timeout=20):
    session = embedded.LocalIpcSession(binary, state, client_name="fleetworks-qa-smoke",
                                       qa_memory_mib=qa_memory_mib, isolated_root=isolated_root,
                                       qa_inference_profile=inference_profile, qa_pack_override=pack_override,
                                       log_filter=log_filter)
    try:
        session.hello()
        ensured, _ = session.request_json({"op": "registration_ensure", "args": {
            "request_id": "qa-smoke-registration", "workstation_ip": None,
            "installation_marker": installation_marker or secrets.token_hex(32),
        }})
        response, _ = session.request_json({"op": "registration_context", "args": {
            "registration_id": ensured["registration_id"], "expected_revision": ensured["revision"],
        }})
        registration = response["context"]

        def request(path, payload=None, *, query=None, expected=200):
            operation = {"settings": "qa_settings", "turns": "qa_turn_submit", "latest": "qa_latest",
                         "history": "qa_history", "threads": "qa_threads", "open_thread": "qa_open_thread",
                         "thread_history": "qa_thread_history", "delete_thread": "qa_delete_thread",
                         "events": "qa_events", "cancel": "qa_cancel"}[path]
            if path == "settings" and payload is not None:
                operation = "qa_settings_update"
            request = {"op": operation}
            if payload is not None or query is not None:
                request["args"] = payload if payload is not None else query
            result, _ = session.request(request, registration=registration)
            data = result["data"]
            statuses = (expected,) if isinstance(expected, int) else expected
            if result["outcome"] == "ok":
                require(200 in statuses, f"IPC {operation} unexpectedly succeeded")
                if path == "delete_thread":
                    require(data["payload"] == "empty", "Deleting a thread returned an unexpected payload")
                    return None
                return data["value"]
            reason = SAFE_REJECTION.get(data.get("message"), "unclassified")
            require(data["status"] in statuses,
                    f"IPC {operation} received {data['status']} ({reason})")
            return None

        yield session, registration, request
        if reject_model_target:
            # Unknown typed operation fields are rejected at the IPC frame boundary.
            session.send_request({"op": "qa_settings_update", "args": {
                "context": authorize(registration), "expected_revision": request("settings")["revision"],
                "enabled": True, "model_target": "flan-t5-base",
            }}, registration=registration)
            frame = embedded.read_frame(session.reader)
            while frame is not None and frame.get("frame") == "event":
                frame = embedded.read_frame(session.reader)
            require(frame is None and session.proc.wait(timeout=40) == 0,
                    "The companion did not fail closed on a caller-selected model")
        else:
            try:
                _, exit_code = session.shutdown(timeout=shutdown_timeout)
            except (TimeoutError, subprocess.TimeoutExpired) as error:
                ack = sanitized_shutdown_ack(session.last_shutdown_ack)
                diagnostics = {
                    "shutdown_timeout": "process_exit" if isinstance(error, subprocess.TimeoutExpired) else "ack",
                    "shutdown_ack": ack,
                }
                if ack is not None and sys.platform == "linux":
                    diagnostics["shutdown_wait_snapshot"] = post_ack_wait_summary(Path(f"/proc/{session.proc.pid}"))
                print(json.dumps(diagnostics), file=sys.stderr, flush=True)
                raise
            require(exit_code == 0, "companion shutdown failed after QA")
    except Exception:
        report_diagnostics(session.stderr_excerpt())
        raise
    finally:
        session.close_unconditionally()


def select_generator(request, context, preference, *, enable=False):
    settings = request("settings")
    update = {"context": context, "expected_revision": settings["revision"],
              "generator_preference": preference}
    if enable:
        update["enabled"] = True
    return request("settings", update)


def exercise_contextual_status(request, context):
    jobs = settled_turn(request, context, "running-jobs-list", "what jobs are running?")
    require(jobs["state"] == "answered"
            and any(finding["source"]["kind"] == "job_count" for finding in jobs["findings"]),
            "The running-jobs list did not cite the active workstation's job count")

    status = settled_turn(request, context, "status-check-shorthand", "status check?")
    require(status["state"] == "answered" and status["findings"],
            "The status shorthand did not return a readiness finding")
    finding = status["findings"][0]
    match = re.search(r"\b(\d+) failed, and ([1-9]\d*) unresolved\b", finding["text"])
    require(match is not None
            and finding["source"] == {"kind": "readiness", "id": "workstation_status_checks"},
            "The status fixture did not report any unresolved checks")
    followed_group = "failed" if match[1] != match[2] else "unresolved"
    follow_up = settled_turn(request, context, "status-check-referent",
                             f"what are the {match[2]} {followed_group} one?")
    require(follow_up["state"] == "answered" and follow_up.get("used_previous_exchange") is True,
            "The shorthand follow-up did not use the preceding status exchange")
    summary = follow_up["findings"][0]
    require(summary["source"] == finding["source"]
            and "unresolved" in summary["text"].casefold()
            and "actor catalog" in summary["text"].casefold(),
            "The follow-up did not identify the unresolved checks from current evidence")
    if followed_group == "failed":
        require(f"The earlier count of {match[2]} was for unresolved checks." in summary["text"],
                "The follow-up omitted the difference between failed and unresolved checks")
    recap = settled_turn(request, context, "recap-last-answer", "What was your last answer?", mode="dialogue")
    used_history = recap.get("used_previous_exchange") is True
    recalled_status = any(word in recap["reply"].casefold()
                          for word in ("unresolved", "status", "checks"))
    if not used_history or not recalled_status:
        print(json.dumps({"qa_smoke_stage": "retained_recall", "used_history": used_history,
                          "recalled_status": recalled_status,
                          "reply_words": len(recap["reply"].split())}), file=sys.stderr)
    require(used_history and recalled_status,
            "The generator could not report the previous answer from retained context")


def exercise_readiness_routes(request, context):
    def open_routes(case):
        turn = settled_turn(request, context, case, "Why isn't actor search ready?")
        require(all(finding["source"] == {"kind": "readiness", "id": "actor_search"}
                    for finding in turn["findings"])
                and "the cause of search unavailability remains unconfirmed" in turn["reply"].casefold(),
                "an empty workstation invented an indexing job or its cause")
        routes = turn.get("next_routes")
        require(isinstance(routes, list) and [route["id"] for route in routes]
                == ["refresh-actor-search", "index-history"],
                "actor search reply omitted its distinct readiness and journal routes")
        return turn, routes

    original, routes = open_routes("actor-search-diagnostic")
    refresh = routes[0]
    route = {"turn_id": original["turn_id"], "route_id": refresh["id"]}
    request("turns", {"request_id": "forged-index-route", "context": context,
                      "question": "Different question", "source": refresh["source"], "next_route": route},
            expected=404)
    refreshed = settled_turn(request, context, "actor-search-fresh", refresh["prompt"],
                             source=refresh["source"], next_route=route)
    require(datetime.fromisoformat(refreshed["findings"][0]["observed_at"])
            > datetime.fromisoformat(original["findings"][0]["observed_at"]),
            "Next readiness reused the previous observation")
    original, routes = open_routes("actor-search-diagnostic-history")
    history = routes[1]
    recorded = settled_turn(request, context, "actor-search-scoped-history", history["prompt"],
                            source=history["source"],
                            next_route={"turn_id": original["turn_id"], "route_id": history["id"]})
    require(any(finding.get("provenance", {}).get("kind") == "historical"
                for finding in recorded["findings"]),
            "Next index-history did not use scoped journal evidence")
    quiet = settled_turn(request, context, "actor-search-no-suggestions",
                         "Why isn't actor search ready? No suggestions.")
    require(not quiet.get("next_routes"), "No suggestions retained Next links")


def exercise_threads(request, context):
    settings = request("settings")
    require(settings.get("supports_threads") and settings.get("supports_thread_deletion"),
            "Embedded did not advertise saved conversations and deletion")
    gateway = {"kind": "readiness", "id": "gateway"}
    search = {"kind": "readiness", "id": "actor_search"}
    guided = settings.get("supports_guided_inbox", False)
    gateway_scope = source_thread(gateway, "qa-smoke-open-gateway" if guided else None)
    empty_scope = source_thread(search, "qa-smoke-open-search" if guided else None)
    general = GENERAL_THREAD
    for scope in (gateway_scope, empty_scope, gateway_scope):
        opened = request("open_thread", source_thread_open_payload(scope))
        require(opened["scope"] == scope and opened["title"], "Ask Assistant did not open the selected source")
    require(len(request("threads")) == 2, "Retrying an open created a duplicate thread")
    require(request("thread_history", empty_scope) == [], "The empty source acquired unrelated messages")
    if guided:
        fresh_scope = source_thread(gateway, "qa-smoke-open-gateway-again")
        fresh = request("open_thread", source_thread_open_payload(fresh_scope))
        require(fresh["scope"] == fresh_scope and len(request("threads")) == 3,
                "A second Ask Assistant launch reused the previous conversation")
        require(request("thread_history", fresh_scope) == [], "The new conversation started with prior messages")
        request("delete_thread", {"context": context, "scope": fresh_scope,
                                  "expected_updated_at": fresh["updated_at"]})

    authored = settled_turn(
        request, context, "gateway-in-thread", READINESS_NOTIFICATION_QUESTION,
        source=gateway, thread=gateway_scope, shortcut=True,
    )
    initial = cited_finding(authored, "readiness", "gateway")
    require(has_scoped_next_routes(authored, gateway_scope),
            "The readiness shortcut did not offer two distinct reads bound to its source thread")
    request("turns", {
        "request_id": authored["request_id"], "context": context, "question": authored["question"],
        "source": search, "thread": empty_scope,
    }, expected=409)
    route = authored["next_routes"][0]
    selection = {"turn_id": authored["turn_id"], "route_id": route["id"]}
    request("turns", {
        "request_id": "inbox-qa-smoke-next-wrong-source", "context": context, "question": route["prompt"],
        "source": search, "thread": empty_scope, "next_route": selection,
    }, expected=404)
    refreshed = settled_turn(
        request, context, "source-next", route["prompt"], source=route["source"],
        thread=gateway_scope, next_route=selection,
    )
    current = cited_finding(refreshed, "readiness", "gateway")
    require(refreshed["thread"] == gateway_scope
            and datetime.fromisoformat(current["observed_at"]) > datetime.fromisoformat(initial["observed_at"]),
            "The readiness Next route did not obtain a fresh observation of its approved source")
    cross_scope = settled_turn(
        request, context, "source-cross-scope", "What is the current memory usage?",
        mode="dialogue", source=gateway, thread=gateway_scope,
    )
    require(cross_scope["thread"] == gateway_scope and is_subject_clarification(cross_scope),
            "A readiness thread answered with evidence from outside its attached source")

    question = settled_turn(
        request, context, "general-memory", thread=general,
        **general_question(guided, "memory", "How much memory is the workstation using?"),
    )
    cited_metric(question, "memory", "memory usage")
    general_turns = [question]
    if guided:
        cpu = settled_turn(
            request, context, "general-cpu", thread=general,
            **general_question(True, "cpu", "What is the current CPU utilization?"),
        )
        require(has_scoped_next_routes(cpu, general), "General CPU did not offer verified Next routes")
        route = cpu["next_routes"][0]
        selection = {"turn_id": cpu["turn_id"], "route_id": route["id"]}
        request("turns", {
            "request_id": "qa-general-altered-next", "context": context, "thread": general,
            "question": "What can I do on this workstation?", "next_route": selection,
        }, expected=404)
        suggested = settled_turn(request, context, "general-verified-next", route["prompt"],
                                 thread=general, next_route=selection)
        require(suggested["thread"] == general and not suggested.get("used_previous_exchange"),
                "Guided Next changed scope or reused an earlier answer")
        general_turns.extend([cpu, suggested])
    else:
        require(has_scoped_next_routes(question, general),
                "General's pressure answer did not offer two distinct unattached prompts")
    notifications = settled_turn(
        request, context, "general-inbox-notifications",
        mode="dialogue", thread=general, inbox_notifications=NOTIFICATION_GROUPS,
        **general_question(guided, "notifications", NOTIFICATION_QUESTION),
    )
    require(notifications["thread"] == general and notifications["reply"] == NOTIFICATION_REPLY,
            "General changed the attached Inbox notification priorities or counts")
    general_turns.append(notifications)
    for label, prompt in (("general-recall", "Can you repeat your last answer?"),
                          ("general-off-topic", "what is 5 * 5?")):
        if guided:
            request("turns", {"request_id": f"qa-{label}", "context": context,
                              "thread": general, "question": prompt}, expected=400)
        else:
            turn = settled_turn(request, context, label, prompt, mode="dialogue", thread=general)
            require(turn["thread"] == general and is_subject_clarification(turn),
                    "Explicit General answered outside its approved evidence")
            general_turns.append(turn)

    removed = settled_turn(
        request, context, "delete-saved-search-thread", "Is actor search ready?",
        source=search, thread=empty_scope,
    )
    require(request("thread_history", empty_scope) == [archived_turn(removed)],
            "The saved reply or its citations differ from the completed exchange")
    entry = next(thread for thread in request("threads") if thread["scope"] == empty_scope)
    deletion = {"context": context, "scope": empty_scope, "expected_updated_at": entry["updated_at"]}
    request("delete_thread", deletion)
    request("delete_thread", deletion)
    request("events", query={"turn_id": removed["turn_id"], "after": 0, "wait_seconds": 0}, expected=404)
    latest = request("latest")
    require(latest is None or latest["turn_id"] != removed["turn_id"],
            "The latest exchange still exposes a deleted thread")

    expected = {
        "source": [turn["turn_id"] for turn in (cross_scope, refreshed, authored)],
        "general": [turn["turn_id"] for turn in reversed(general_turns)],
        "deletion": deletion,
        "deleted_request": {"request_id": removed["request_id"], "context": context,
                            "question": removed["question"], "source": search, "thread": empty_scope},
    }
    verify_thread_history(request, gateway_scope, empty_scope, expected)
    return gateway_scope, empty_scope, expected


def verify_thread_history(request, gateway_scope, empty_scope, expected):
    general = GENERAL_THREAD
    threads = request("threads")
    require(len(threads) == 2 and all(scope in [thread["scope"] for thread in threads]
                                     for scope in (general, gateway_scope)),
            "Deleting a source thread changed the remaining saved conversations")
    # A deleted source must be inaccessible. Only a newly opened source returns
    # a successful empty transcript. Check the same contract after restart.
    request("thread_history", empty_scope, expected=404)
    for scope, ids in ((gateway_scope, expected["source"]), (general, expected["general"])):
        turns = request("thread_history", scope)
        require([turn["turn_id"] for turn in turns] == ids
                and all(turn["thread"] == scope and turn.get("reply") and not turn.get("next_routes")
                        and not turn.get("provisional_reply") for turn in turns),
                "A saved transcript contained missing, unscoped, or active data")


def verify_disabled_threads(request, source_scope):
    require(request("threads") == [] and request("thread_history", GENERAL_THREAD) == [],
            "Turning Brain off retained saved conversations")
    request("thread_history", source_scope, expected=503)


def verify_profile_override(binary, state, *, worker_path=None):
    profile = checked_inference_profile({
        "thinking_input_target": 416, "thinking_input_max": 416,
        "writing_input_target": 432, "writing_input_max": 432,
        "trace_target": 48, "trace_max": 48,
    })
    with embedded_qa_session(binary, state, inference_profile=profile) as (session, registration, request):
        context = authorize(registration)
        before = request("settings")
        updated = request("settings", {"context": context, "expected_revision": before["revision"],
                                       "enabled": True})
        ready = ready_model(request, "gpt2-small", updated=updated)

        def model():
            return embedded_tree(session.proc.pid, worker_path=worker_path)

        require(len(model()) == 1, "The expected worker was not selected with the profile override")
        reply = settled_turn(request, context, "profile-override", "hi", mode="dialogue", profile=profile)
        require(reply["thinking_trace"]["input_window_tokens"] == profile["thinking_input_target"]
                and reply["context"]["window_tokens"] == profile["writing_input_target"],
                "an actual inference pass skipped the profile override")
        stop_model(request, registration, model, ready)
        return {"profile": profile, "thinking": reply["thinking_trace"]["input_tokens"],
                "thinking_window": reply["thinking_trace"]["input_window_tokens"],
                "trace_tokens": reply["thinking_trace"]["output_tokens"],
                "writing": reply["context"]["peak_input_tokens"],
                "writing_output_tokens": reply["writing_output_tokens"]}


def verify_missing_pack(binary, state, marker):
    """Exercise the Linux companion without its bundle before offline provisioning."""
    with tempfile.TemporaryDirectory(dir=state.parent, prefix="unprovisioned-") as temporary:
        root = Path(temporary)
        # Keep the verified app intact. A standalone copy cannot discover its bundled pack.
        standalone = root / "companion"
        shutil.copyfile(binary, standalone)
        standalone.chmod(0o700)
        require(pack.sha256(standalone) == pack.sha256(binary), "Standalone companion digest changed")
        with embedded_qa_session(standalone, state, isolated_root=root, installation_marker=marker) as (
                session, registration, request):
            context = authorize(registration)
            before = request("settings")
            require(not before["enabled"] and before["phase"] == "off", "Unprovisioned Assistant was enabled")
            turn = {"request_id": "offline-disabled", "context": context, "question": SUMMARY_QUESTION}
            request("turns", turn, expected=503)
            request("settings", {"context": context, "expected_revision": before["revision"], "enabled": True})
            current = until(lambda: request("settings"), lambda value: value["phase"] != "starting",
                            "Missing Assistant pack did not settle", timeout=40)
            generator = current["generator"]
            require(current["enabled"] and current["phase"] == "unavailable"
                    and current.get("availability_reason") == "pack_missing" and generator["phase"] == "unavailable"
                    and generator["reason"] == "pack_missing" and generator["effective"] is None,
                    "Missing Assistant pack did not report an unavailable generator")
            request("turns", {**turn, "request_id": "offline-missing"}, expected=503)
            require(request("latest") is None and request("threads") == [],
                    "An unavailable Assistant retained a turn or attached a source")

            def model():
                return embedded_tree(session.proc.pid)

            require(not model(), "A worker launched without an Assistant pack")
            stop_model(request, registration, model, current)
            return context


def named_default_startup(args, binary, digests):
    with tempfile.TemporaryDirectory(prefix="fleetworks-embedded-qa-named-") as temporary:
        root = Path(temporary)
        state = root / "state"
        state.mkdir(mode=0o700)
        marker = secrets.token_hex(32)
        prior_context = verify_missing_pack(binary, state, marker)
        pack.install(argparse.Namespace(archive=args.archive, output=root / "pack", state_dir=state,
                                        target=digests["target"], archive_sha256=digests["archive_sha256"],
                                        manifest_sha256=digests["manifest_sha256"], chat_model="gpt2-small"))
        require((state / "qa-model-packs/gpt2-small.json").is_file()
                and not (state / "qa-pack.json").exists()
                and not (state / "qa-model-assets").exists(),
                "Named GPT startup requires only the named pack and an empty model cache")
        with embedded_qa_session(binary, state, qa_memory_mib=None, installation_marker=marker) as (
                session, registration, request):
            context = authorize(registration)
            require(context == prior_context, "Provisioning changed the Assistant registration")
            require(request("latest") is None and request("threads") == [],
                    "Provisioning restored a rejected question or attached a source")
            enabled = select_generator(request, context, "automatic", enable=True)
            ready = ready_model(request, "gpt2-small", updated=enabled)
            answer = settled_turn(request, context, "named-default-automatic", SUMMARY_QUESTION)
            require(all(finding["source"]["kind"] == "readiness" for finding in answer["findings"]),
                    "The named GPT worker did not preserve grounded readiness citations")
            require(ready["generator"]["preference"] == "automatic"
                    and ready["generator"]["effective"] == "gpt2-small",
                    "The legacy Automatic preference did not select GPT-2 Small")

            def model():
                return embedded_tree(session.proc.pid)

            auto_worker, = model()
            explicit = select_generator(request, context, "gpt2_small")
            ready = ready_model(request, "gpt2-small", updated=explicit)
            gpt_worker, = model()
            require(ready["generation"] == explicit["generation"]
                    and ready["generator"]["preference"] == "gpt2_small"
                    and ready["generator"]["effective"] == "gpt2-small"
                    and gpt_worker != auto_worker,
                    "Changing from Automatic to GPT did not warm the new generation")
            retained = request("events", query={"turn_id": answer["turn_id"], "after": answer["cursor"],
                                                "wait_seconds": 0})
            require(retained["turn"] == answer and not retained["events"],
                    "Changing generator cleared a completed exchange or duplicated its terminal event")
            explicit_answer = settled_turn(request, context, "explicit-gpt", SUMMARY_QUESTION)
            require(explicit_answer["model_target"] == "gpt2-small"
                    and explicit_answer["model_generation"] == ready["generation"],
                    "Turn provenance did not identify the explicit GPT worker and generation")

            for preference in ("julia1_q8", "vllm_d3_edge_q8", "rules_only"):
                updated = request("settings", {"context": context, "expected_revision": ready["revision"],
                                               "decision_preference": preference})
                ready = request("settings")
                require("decision" not in ready and ready.get("supports_next_routes") is True
                        and updated["generation"] == explicit_answer["model_generation"]
                        and ready["generator"]["effective"] == "gpt2-small" and model() == [gpt_worker],
                        "A legacy Decision preference changed the active worker or its settings")

            still_warm = settled_turn(request, context, "legacy-settings-kept-generator", "hi", mode="dialogue")
            require(still_warm["model_generation"] == explicit_answer["model_generation"]
                    and model() == [gpt_worker]
                    and still_warm["thinking_trace"]["input_tokens"] <= 512
                    and still_warm["thinking_trace"]["output_tokens"] <= 64
                    and still_warm["context"]["window_tokens"] == 512,
                    "The ordinary strict turn missed the built-in Thinking and Writing budgets")

            exercise_contextual_status(request, context)
            exercise_readiness_routes(request, context)
            thread_evidence = exercise_threads(request, context)
        with embedded_qa_session(binary, state, qa_memory_mib=None, installation_marker=marker) as (
                session, reopened, request):
            require(authorize(reopened) == context, "Companion restart did not recover the same registration")
            verify_thread_history(request, *thread_evidence)
            _, removed_scope, expected = thread_evidence
            request("turns", expected["deleted_request"], expected=404)
            deletion = expected["deletion"]
            replacement_scope = removed_scope
            if removed_scope["kind"] == "source_instance":
                request("open_thread", source_thread_open_payload(removed_scope), expected=404)
                replacement_scope = source_thread(removed_scope["source"], "qa-smoke-reopen-search")
            reopened_thread = request("open_thread", source_thread_open_payload(replacement_scope))
            require(reopened_thread["scope"] == replacement_scope
                    and reopened_thread["updated_at"] > deletion["expected_updated_at"],
                    "Opening a replacement for a deleted thread reused its prior version")
            if replacement_scope != removed_scope:
                request("delete_thread", deletion)
            request("delete_thread", {**deletion, "scope": replacement_scope}, expected=409)
            require(reopened_thread in request("threads") and request("thread_history", replacement_scope) == [],
                    "A stale delete affected the newly opened empty thread")
            settings = request("settings")
            request("settings", {"context": context, "expected_revision": settings["revision"], "enabled": False})
            verify_disabled_threads(request, thread_evidence[0])
        return {"missing_pack_recovered": True, "selected_model": "gpt2-small",
                "grounded_answer": True, "explicit_gpt_worker": True,
                "legacy_settings_kept_generator": True, "typed_next_routes": True,
                "contextual_status_used_generator": True, "threads_survived_restart": True,
                "bound_source_shortcut_and_next": True, "explicit_general_scope": True,
                "general_fresh_turns": True, "thread_deletion_survived_restart": True}


def bundled_inbox_worker(app, digests):
    linux = digests["target"] == "x86_64-unknown-linux-gnu"
    manifest_root, resource_root = (("share/fleetworks", "share/fleetworks/resources") if linux
                                    else ("Contents/Resources", "Contents/Resources"))
    manifest = json.loads((app / manifest_root / "fleetworks-manifest.json").read_text())
    bundled = manifest.get("inbox_qa_pack")
    if bundled is None:
        return None
    relative_path = f"{resource_root}/inbox-qa-pack"
    require(manifest["revision"] == digests["source_sha"] and manifest["target"] == digests["target"]
            and bundled["relative_path"] == relative_path and bundled["model_target"] == "gpt2-small"
            and bundled["archive_sha256"] == digests["archive_sha256"]
            and bundled["manifest_sha256"] == digests["manifest_sha256"],
            "The bundled worker and standalone smoke pack are from different builds")
    return (app / relative_path / pack.WORKER).resolve(strict=True)


def run_embedded(args):
    # Run this program inside a network-denied environment for release verification.
    require(not any((Path.home() / path).exists() for path in (
        ".cache/torch", ".cache/huggingface", ".cache/.rustbert")), "use a fresh HOME for the offline smoke")
    binary = embedded.resolve_companion_binary(app=args.app)
    digests = json.loads(args.digests.read_text())
    bundled_worker = bundled_inbox_worker(args.app, digests)
    linux = digests["target"] == "x86_64-unknown-linux-gnu"
    if linux:
        require({name for _, name in socket.if_nameindex()} == {"lo"},
                "Run the Linux QA smoke in a network namespace with only loopback")
    with tempfile.TemporaryDirectory(prefix="fleetworks-embedded-qa-") as temporary:
        root = Path(temporary)
        state = root / "state"
        state.mkdir(mode=0o700)
        if bundled_worker is None:
            pack.install(argparse.Namespace(archive=args.archive, output=root / "pack", state_dir=state,
                                            target=digests["target"], archive_sha256=digests["archive_sha256"],
                                            manifest_sha256=digests["manifest_sha256"]))
        with embedded_qa_session(binary, state, reject_model_target=True) as (session, registration, request):

            def model():
                return embedded_tree(session.proc.pid, worker_path=bundled_worker)

            def readiness():
                value, _ = session.request_json({"op": "workstation_readiness"}, registration=registration)
                return bool(value.get("deployment_id"))

            def running_jobs():
                value, _ = session.request_json({"op": "jobs_list", "args": {"sort": "newest"}}, registration=registration)
                require(value["dashboard_counts_scope"] == "unfiltered_top_level_workstation_activity",
                        "IPC jobs dashboard counts used the wrong scope")
                return value["counts"]["active"]

            for stage in ("downloading_pack", "verifying_pack"):
                with pack.pack_progress(state, stage):
                    settings = request("settings")
                    require(settings["phase"] == "off" and settings.get("startup_stage") == stage and not model(),
                            f"Embedded did not expose the advisory {stage} installer stage")
            require(not request("settings").get("startup_stage"), "Installer progress lingered after its producer exited")
            result = exercise(request, registration, model, readiness, running_jobs)
            result["installer_stages"] = ["downloading_pack", "verifying_pack"]
            if bundled_worker is not None:
                require(not any((state / name).exists()
                                for name in ("qa-pack.json", "qa-model-packs", "qa-model-assets")),
                        "Bundled GPT-2 required a pack pointer or model download")
                result["bundled_worker"] = True
            attestation = session.transport_attestation
        # The override uses the same verified worker with a fresh Embedded registration.
        override_state = root / "profile-override-state"
        override_state.mkdir(mode=0o700)
        if bundled_worker is None:
            shutil.copy2(state / "qa-pack.json", override_state / "qa-pack.json")
        else:
            pack.install(argparse.Namespace(archive=args.archive, output=root / "previous-pack",
                                            state_dir=override_state, target=digests["target"],
                                            archive_sha256=digests["archive_sha256"],
                                            manifest_sha256=digests["manifest_sha256"]))
        result["profile_override"] = verify_profile_override(binary, override_state, worker_path=bundled_worker)
        if bundled_worker is not None:
            result["bundled_worker_preferred_over_installed_pack"] = True

    if linux:
        result["named_default_startup"] = named_default_startup(args, binary, digests)

    with tempfile.TemporaryDirectory(prefix="fleetworks-embedded-qa-stop-") as temporary:
        root = Path(temporary)
        state = root / "state"
        state.mkdir(mode=0o700)
        worker, pointer = pack.install_gated_fixture(args.archive, root / "pack", args.gated_worker, digests)
        if bundled_worker is None:
            descriptor = os.open(state / "qa-pack.json", os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
            with os.fdopen(descriptor, "w") as file:
                json.dump(pointer, file)
        override = pointer if bundled_worker is not None else None
        with embedded_qa_session(binary, state, pack_override=override) as (session, registration, request):
            require(session.transport_attestation == attestation, "Stop fixture did not negotiate the same socket")
            def gated_model():
                return embedded_tree(session.proc.pid, worker_path=worker)

            cancellation = cancel_running_embedded_turn(request, registration, gated_model)
            stop_model(request, registration, gated_model, request("settings"))
            cancellation.update(cancel_running_embedded_turn(request, registration, gated_model, draft=True))
            stop_model(request, registration, gated_model, request("settings"))
            expiry = expired_operational_turn_keeps_generator(request, registration, gated_model)
            stop_model(request, registration, gated_model, request("settings"))
            result["attached_job_thinking_expiry"] = attached_expiry = {}
            try:
                attached_job_expiry_keeps_generator(session, registration, request, gated_model, attached_expiry)
            except (KeyError, OSError, ValueError):
                print(json.dumps({"attached_job_thinking_expiry": attached_expiry}), file=sys.stderr)
                raise

    return {"runtime": attestation["transport"], "transport_attestation": attestation, "target": digests["target"],
            "source_sha": digests["source_sha"], "manual_model_target_rejected": True,
            **result, **cancellation, **expiry}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="runtime", required=True)
    local = modes.add_parser("embedded")
    local.add_argument("--app", type=Path, required=True)
    local.add_argument("--archive", type=Path, required=True)
    local.add_argument("--digests", type=Path, required=True)
    local.add_argument("--gated-worker", type=Path, required=True)
    catalog = modes.add_parser("catalog", help="Run the offline bundled catalog smoke for the verified Linux PR package")
    catalog.add_argument("--app", type=Path, required=True)
    catalog.add_argument("--revision", required=True)
    catalog.add_argument("--run-id", required=True)
    catalog.add_argument("--run-attempt", required=True)
    catalog.add_argument("--stage-only", action="store_true", help="Verify single-copy bundled staging without seeding")
    args = parser.parse_args()
    if args.runtime == "embedded":
        os.environ["RUST_LOG"] = "warn,argos_api_host::inbox_qa_service=info"
        result = run_embedded(args)
    else:
        try:
            result = run_catalog(args)
        except (OSError, ValueError, KeyError) as error:
            result = {
                "source_sha": args.revision, "run_id": args.run_id, "run_attempt": args.run_attempt,
                "bundled_catalog": {"status": "failed", "stage": "package_preflight",
                                    "failure_type": type(error).__name__},
            }
    print(json.dumps(result, indent=2))
    return int(result.get("bundled_catalog", {}).get("status") == "failed")


if __name__ == "__main__":
    sys.exit(main())
