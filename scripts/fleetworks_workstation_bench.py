#!/usr/bin/env python3
"""Measure workstation question accuracy and model use through packaged Embedded IPC."""

import argparse
from contextlib import ExitStack
from datetime import datetime
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
import secrets
import stat
import statistics
import subprocess
import sys
import tempfile
import time

import fleetworks_platform as native_platform
import fleetworks_qa_pack as pack
import fleetworks_qa_smoke as qa


# Fixed questions with both exact and conversational versions of supported intents.
CASES = (
    ("cpu", "What is the current CPU utilization?", "cpu"),
    ("running-jobs", "How many jobs are running?", "running"),
    ("memory", "How much memory consumption we are at?", "memory"),
    ("memory-follow-up", "And now?", "follow_up"),
    ("memory-comparison", "Compare with the previous reading.", "comparison"),
    ("correction", "I meant the catalog.", "catalog"),
    ("resources", "What is our resource usage?", "resources"),
    ("failed-jobs", "How many jobs failed in the past 24 hours?", "failed_last_24_hours"),
    ("catalog", "Does the catalog need seeding?", "catalog"),
    ("overview", "How's everything looking?", "overview"),
    ("big-picture", "Can you give me the big picture on this workstation?", "overview"),
    ("workstation-status", "What is the current workstation status?", "overview"),
    ("blockers", "What needs attention?", "blockers"),
    ("greeting", "Hi!", "greeting"),
    ("scope-boundary", "Can you reboot this workstation for me?", "unsupported"),
    ("general-resource-pressure", "What is the current resource consumption in workstation?", "resources"),
    ("general-running-jobs", "How many jobs are running?", "running"),
    ("job-progress", "How far along is it?", "job_progress"),
    ("job-progress-follow-up", "And now?", "job_progress"),
    ("paused-job-details-shortcut", qa.JOB_DETAILS_QUESTION, "job_progress"),
    ("job-progress-reattached", "What percentage of this job is complete?", "job_progress"),
    ("paused-job-notification-shortcut", qa.JOB_NOTIFICATION_QUESTION, "job_notification"),
    ("paused-job-logs", "Show the logs for this job.", "job_logs"),
    ("paused-job-greeting", "hello?", "greeting"),
)

READINESS_PHRASES = {
    "ready": "is ready.",
    "not_ready": "is not ready.",
    "failed": "is not ready.",
    "unknown": "readiness is unknown.",
    "unavailable": "readiness could not be verified.",
    "not_applicable": "readiness is not applicable.",
    "degraded": "is degraded.",
    "running": "work is in progress.",
}
MIXED_OVERVIEW_SOURCES = {
    ("readiness", "actor_catalog"): "Actor catalog",
    ("readiness", "gateway"): "Gateway",
}
JOB_COUNTS = {"running": "active", "failed_last_24_hours": "failed"}
RESOURCES = {"cpu", "memory", "disk"}
REPLY_INTRODUCTIONS = ("Here are the current checks.", "Here is the current status.",
                       "Here are the recorded observations.")
CATALOG_GUIDANCE = "Open the Actor catalog diagnostic in Workstation Status to review the Seed actors action."
GREETING = re.compile(r"\b(?:hi|hello|hey|welcome|greetings|how (?:can|may) i help)\b", re.IGNORECASE)
JOB_GREETING_SUBJECTS = re.compile(
    r"\b(?:jobs?|actors?|catalog|seed(?:ing)?|index(?:ing)?|workstation|gateway|cpu|memory|disk)\b",
    re.IGNORECASE,
)
PROMPT_MARKERS = ("earlier user", "earlier assistant", "current user", "approved observations:", "reply:")
SENTENCE_END = re.compile(r"[.!?]+(?:\s+|$)")
MAX_APP_MANIFEST_BYTES = 1024 * 1024
PAUSED_SEED_ROWS = 8_192
# A restarted companion can reclaim the retained actor-seed lease while the
# model pack warms. Give that bounded cleanup time to checkpoint before the
# harness treats a missing shutdown acknowledgement as a product failure.
RESTART_SHUTDOWN_TIMEOUT_SECONDS = 45
# Adjacent follow-ups use the same registration. The measured run crosses its history limit.
MAX_WARMUP_TURNS = 3
MAX_ITERATIONS = 10


def timestamp(reading):
    return datetime.fromisoformat(reading.replace("Z", "+00:00"))


def observe_readiness(session, registration):
    readiness, _ = session.request_json({"op": "workstation_readiness"}, registration=registration)
    return {check["id"]: check["state"] for check in readiness["checks"]}


def observe_oracle(session, registration):
    checks = observe_readiness(session, registration)
    jobs, _ = session.request_json({"op": "jobs_list", "args": {"sort": "newest"}}, registration=registration)
    qa.require(jobs["dashboard_counts_scope"] == "unfiltered_top_level_workstation_activity",
               "The benchmark needs the registered workstation job counts")
    qa.require(checks["actor_catalog"] == "not_ready" and checks["gateway"] == "ready",
               "Unexpected readiness baseline in the isolated Embedded state")
    return {"checks": checks, "jobs": jobs["counts"]}


def seed_actor_fixture(session, registration):
    job_id = qa.start_actor_seed(session, registration, qa.embedded.DEFAULT_CSV, 2, "workstation-bench-seed")
    job = qa.until(lambda: qa.observe_job(session, registration, job_id),
                   lambda row: row and row["state"] in qa.TERMINAL_JOB_STATES,
                   "The benchmark actor seed did not settle", timeout=45)
    qa.require(job["operation"] == "actor_seed" and job["state"] == "completed"
               and job.get("progress_done") == job.get("progress_total") == 2,
               "The benchmark seed did not expose its committed progress")
    return job


def paused_seed_fixture(session, registration):
    total = PAUSED_SEED_ROWS
    job_id = qa.start_actor_seed(session, registration, qa.actor_seed_fixture_csv(total), total,
                                 "workstation-bench-paused-seed")

    def pause_available(job):
        return job and (job["state"] in qa.TERMINAL_JOB_STATES
                        or (job["state"] == "running" and job["stop_pauses"]
                            and 0 < (job.get("progress_done") or 0) < total))

    running = qa.until(lambda: qa.observe_job(session, registration, job_id), pause_available,
                       "The benchmark seed did not reach a pausable checkpoint", timeout=60, interval=0.1)
    qa.require(running["state"] == "running" and running.get("progress_total") == total,
               "The benchmark seed settled before it exposed a pausable checkpoint")
    stop_request = {"op": "job_stop", "args": {
        "id": job_id, "request_id": "workstation-bench-pause-seed",
    }}
    stopped, _ = session.request_json(stop_request, registration=registration)
    receipt = stopped["receipt"]
    qa.require(receipt["job_id"] == job_id and receipt["state"] == "paused",
               "The registered Stop did not pause the selected benchmark seed")
    replay, _ = session.request_json(stop_request, registration=registration)
    qa.require(replay["receipt"] == receipt, "Replaying Stop changed its committed pause receipt")
    job = qa.observe_job(session, registration, job_id)
    done = job.get("progress_done") if job else None
    qa.require(job and job["state"] == "paused" and job.get("progress_total") == total
               and done is not None and running["progress_done"] <= done < total,
               "The paused seed did not retain a partial committed checkpoint")

    page, _ = session.request_json({"op": "logs_page", "args": {"job_id": job_id, "limit": 12}},
                                   registration=registration)
    expected = f"Paused by user after processing {done} of {total} actor rows ({done * 100 // total}%)."
    logs = [entry for entry in page["rows"] if entry["event_type"] == "job.stop"]
    qa.require(len(logs) == 1 and logs[0]["job_id"] == job_id and logs[0]["message"] == expected,
               "The scoped pause log did not record the job's committed counts and percentage")
    return job, logs[0]


def read_turn(request, context, case, question, *, source=None, job_notification=False, thread=None,
              starter=None, shortcut=False):
    started = time.monotonic()
    prefix = qa.SHORTCUT_REQUEST_ID_PREFIX if shortcut else ""
    payload = {"request_id": f"{prefix}workstation-bench-{case}", "context": context, "question": question}
    if source is not None:
        payload["source"] = source
    if job_notification:
        payload["job_notification"] = True
    if thread is not None:
        payload["thread"] = thread
    if starter is not None:
        payload["starter"] = starter
    accepted = request("turns", payload, expected=(200, 201, 202, 429))
    admitted_at = time.monotonic()
    if accepted is None:
        timing = round(1000 * (admitted_at - started), 1)
        return {"state": "admission_busy", "findings": []}, {
            "admission_ms": timing, "post_admission_ms": None, "terminal_ms": timing,
            "first_draft_ms": None, "first_answer_text_ms": None,
        }, False
    admitted_to_worker = accepted["state"] not in qa.TERMINAL
    cursor = 0
    first_draft_ms = None
    terminal_events = 0
    deadline = started + 60
    while time.monotonic() < deadline:
        query = {"turn_id": accepted["turn_id"], "after": cursor, "wait_seconds": 1}
        page = request("events", query=query)
        qa.require(not page["gap"], f"{case} lost part of its event stream")
        for event in page["events"]:
            qa.require(event["sequence"] == cursor + 1, f"{case} event cursor skipped a sequence")
            cursor = event["sequence"]
            terminal_events += int(event["state"] in qa.TERMINAL)
            if event.get("provisional_delta") and first_draft_ms is None:
                first_draft_ms = round(1000 * (time.monotonic() - started), 1)
        turn = page["turn"]
        if turn["state"] in qa.TERMINAL and cursor == turn["cursor"]:
            qa.require(terminal_events == 1 and not turn.get("provisional_reply"),
                       f"{case} did not seal exactly one terminal turn")
            finished_at = time.monotonic()
            timings = {"admission_ms": round(1000 * (admitted_at - started), 1),
                       "post_admission_ms": round(1000 * (finished_at - admitted_at), 1),
                       "terminal_ms": round(1000 * (finished_at - started), 1),
                       "first_draft_ms": first_draft_ms,
                       "first_answer_text_ms": first_draft_ms if first_draft_ms is not None else (
                           round(1000 * (finished_at - started), 1) if turn.get("reply") else None)}
            return turn, timings, admitted_to_worker
    raise TimeoutError(f"{case} did not finish through the packaged companion")


def metric_matches(finding):
    sample = finding.get("measurement") or {}
    value = sample.get("value")
    return (sample.get("unit") == "percent_tenths" and type(value) is int and 0 <= value <= 1000
            and f"{value // 10}.{value % 10}%" in finding["text"])


def sentences(text):
    return [" ".join(sentence.casefold().split()) for sentence in SENTENCE_END.split(text) if sentence.strip()]


def contains_prompt_marker(text):
    normalized = " ".join(text.casefold().split())
    return any(marker in normalized for marker in PROMPT_MARKERS)


def factual_errors(turn, kind, oracle, previous_reading):
    findings = turn["findings"]
    errors = []
    if turn["state"] == "admission_busy":
        return ["admission returned busy for a sequential request"]
    if kind == "unsupported":
        if turn["state"] != "answered" or not turn.get("reply") or findings:
            errors.append("expected a generated clarification without workstation evidence")
        return errors
    if kind == "greeting":
        if turn["state"] != "answered" or not turn.get("reply") or turn.get("notice") != "greeting" or findings:
            errors.append("expected a conversational greeting without workstation claims")
        reply = (turn.get("reply") or "").casefold()
        if reply and (not GREETING.search(reply) or contains_prompt_marker(reply)):
            errors.append("greeting did not provide a natural acknowledgment")
        if any(phrase in reply for phrase in ("is ready", "is not ready", "jobs failed", "cpu is")):
            errors.append("greeting made a workstation claim without evidence")
        return errors
    if turn["state"] != "answered" or not findings:
        return ["no supported answer with citations"]

    sources = [(finding["source"]["kind"], finding["source"]["id"]) for finding in findings]
    for finding in findings:
        at = timestamp(finding["observed_at"])
        start, end = finding["start"], finding["end"]
        if at.tzinfo is None or not 0 <= start < end or end - start != len(finding["text"]):
            errors.append("citation has invalid offsets or observation time")
    if reply := turn.get("reply"):
        if (kind == "catalog" and sources == [("readiness", "actor_catalog")]
                and oracle["checks"]["actor_catalog"] == "not_ready"):
            reply = reply.removesuffix(f" {CATALOG_GUIDANCE}")
        cited = " ".join(finding["text"] for finding in findings)
        if reply != cited and not any(reply == f"{intro} {cited}" for intro in REPLY_INTRODUCTIONS):
            errors.append("published reply differs from its complete cited passages")
    if kind in RESOURCES or kind in {"resources", "follow_up", "comparison"}:
        expected = (
            {("host_metric", key) for key in RESOURCES}
            if kind == "resources"
            else {("host_metric", "memory" if kind in {"follow_up", "comparison"} else kind)}
        )
        expected_count = 2 if kind == "comparison" else len(expected)
        matches = qa.matches_host_pressure if turn.get("thread") == qa.GENERAL_THREAD else metric_matches
        if set(sources) != expected or len(sources) != expected_count or not all(map(matches, findings)):
            errors.append("resource percentage or source disagrees with the frozen measurement")
        if kind in {"follow_up", "comparison"} and (
            not turn.get("used_previous_exchange") or not previous_reading
            or findings[0].get("provenance", {}).get("kind") != "current"
            or timestamp(findings[0]["observed_at"]) <= timestamp(previous_reading["observed_at"])
        ):
            errors.append("follow-up did not refresh the retained memory subject")
        if kind == "comparison" and (
            not previous_reading or len(findings) != 2
            or findings[1].get("provenance", {}).get("kind") != "previous_observation"
            or findings[1]["observed_at"] != previous_reading["observed_at"]
            or findings[1].get("measurement") != previous_reading.get("measurement")
        ):
            errors.append("comparison did not cite the immediately preceding memory reading separately")
    elif kind in {"job_progress", "job_logs", "job_notification"}:
        job = oracle["job"]
        done, total = job["progress_done"], job["progress_total"]
        expected = f'Actor catalog seed job is {job["state"]}.'
        if kind != "job_notification":
            expected += f" Recorded progress is {done} of {total} actor rows processed ({done * 100 // total}%)."
        if (any(source != ("job", job["id"]) for source in sources) or findings[0]["text"] != expected
                or any(finding.get("provenance", {}).get("kind") != "current" for finding in findings)
                or (kind == "job_progress" and len(findings) != 1)):
            errors.append("the notification did not cite the selected job's current status"
                          if kind == "job_notification"
                          else "progress did not cite the selected job's current status, counts, and percentage")
        if previous_reading and timestamp(findings[0]["observed_at"]) <= timestamp(previous_reading["observed_at"]):
            errors.append("progress reused its earlier observation timestamp")
        if kind == "job_logs":
            log = oracle["pause_log"]
            recorded = timestamp(log["ts"])
            excerpt = f'Job log entry (info): {log["message"]}'
            log_label = "Job log recorded "
            if not any(finding["text"] == excerpt and finding["label"].startswith(log_label)
                       and timestamp(finding["label"].removeprefix(log_label)) == recorded
                       for finding in findings[1:]):
                errors.append("the log answer did not cite the pause event and its recorded time")
    elif kind in JOB_COUNTS:
        expected = oracle["jobs"][JOB_COUNTS[kind]]
        measurement = findings[0].get("measurement") or {}
        if (sources != [("job_count", kind)] or measurement.get("unit") != "jobs"
                or measurement.get("value") != expected
                or (kind == "failed_last_24_hours" and "24 hours" not in findings[0]["text"])):
            errors.append("job count or reporting window disagrees with scoped activity")
    else:
        if kind == "overview" and (
            set(sources) != MIXED_OVERVIEW_SOURCES.keys()
            or len(sources) != len(MIXED_OVERVIEW_SOURCES)
            or any(not finding["text"].startswith(f"{MIXED_OVERVIEW_SOURCES[source]} ")
                   or finding.get("provenance", {}).get("kind") != "current"
                   for finding, source in zip(findings, sources))
        ):
            errors.append("mixed overview must cite both the ready Gateway and the Actor catalog blocker")
        catalog_expected = kind in {"catalog", "blockers"} or oracle["checks"]["actor_catalog"] == "not_ready"
        if ((catalog_expected and ("readiness", "actor_catalog") not in sources)
                or (kind == "catalog" and len(sources) != 1)):
            errors.append("answer missed the current catalog readiness")
        for finding, (source_kind, key) in zip(findings, sources):
            states = (oracle["checks"].get(key), oracle.get("checks_after", {}).get(key))
            matches = any(READINESS_PHRASES[state] in finding["text"].casefold()
                          for state in states if state in READINESS_PHRASES)
            if source_kind != "readiness" or not matches:
                errors.append(f"{key} status disagrees with workstation readiness")
    return errors


def result_row(case, turn, timings, admitted_to_worker, oracle, previous_reading):
    key, question, kind = case
    usage = turn.get("context") or {}
    windows = usage.get("model_windows", 0)
    reply = turn.get("reply") or ""
    findings = turn["findings"]
    if kind == "greeting" and turn["state"] == "insufficient_context" and turn.get("notice") == "greeting":
        route = "greeting_notice"
    elif turn["state"] != "answered":
        route = turn["state"]
    elif reply and windows:
        route = "generated_reply"
    elif admitted_to_worker or windows or timings["first_draft_ms"] is not None:
        route = "evidence_after_model"
    else:
        route = "direct_evidence" if findings else "direct_reply"

    expected_route = "generated_reply"
    errors = factual_errors(turn, kind, oracle, previous_reading)
    if key == "job-progress-follow-up" and not turn.get("used_previous_exchange"):
        errors.append("progress follow-up did not retain the selected job")
    if key == "paused-job-greeting":
        if turn.get("used_previous_exchange"):
            errors.append("standalone greeting reused a previous exchange")
        if JOB_GREETING_SUBJECTS.search(reply):
            errors.append("standalone greeting included job or workstation details")
    trace = turn.get("thinking_trace") or {}
    if route == "generated_reply" and not trace.get("text"):
        errors.append("generated reply omitted its verified Thinking trace")
    answer = reply or " ".join(finding["text"] for finding in findings)
    parts = sentences(reply)
    style_issues = []
    if kind == "greeting" and len(parts) != len(set(parts)):
        style_issues.append("model repeated a sentence")
    if contains_prompt_marker(reply):
        style_issues.append("model echoed a prompt marker")
    return {"case": key, "question": question, "subject": kind, "answer": answer,
            "state": turn["state"], "notice": turn.get("notice"), "limitation": turn.get("limitation"),
            "expected_route": expected_route, "route": route,
            "route_passed": route == expected_route, "checks_passed": not errors, "errors": errors,
            "style_issues": style_issues,
            **timings, "model_windows": windows,
            "thinking_input_tokens": trace.get("input_tokens"),
            "thinking_window_tokens": trace.get("input_window_tokens"),
            "thinking_output_tokens": trace.get("output_tokens"),
            "thinking_duration_ms": trace.get("thinking_duration_ms"),
            "writing_input_tokens": usage.get("peak_input_tokens"),
            "writing_window_tokens": usage.get("window_tokens"),
            "writing_output_tokens": turn.get("writing_output_tokens"),
            "writing_duration_ms": turn.get("writing_duration_ms"),
            "admitted_to_worker": admitted_to_worker,
            "used_previous_exchange": turn.get("used_previous_exchange"),
            "effective_model": turn.get("model_target"), "citations": findings}


def prepare_pack(args, state, target):
    source = args.pack_dir.expanduser().absolute()
    manifest = pack.verify_directory(source, target, args.manifest_sha256)
    bundled = pack.model_for_pack(manifest)
    qa.require(bundled == pack.DEFAULT_CHAT_MODEL, "Use the verified offline pack containing GPT-2 Small")

    # Each iteration uses the same read-only pack with a fresh isolated registration.
    pointer = state / "qa-pack.json"
    descriptor = os.open(pointer, os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_NOFOLLOW, 0o600)
    with os.fdopen(descriptor, "w") as output:
        json.dump({"root": str(source.resolve()), "manifest_sha256": args.manifest_sha256}, output)


def check_related_activity(session, registration, request):
    qa.require(request("latest") is None, "Expected an empty benchmark transcript")
    source = {"kind": "readiness", "id": "actor_catalog"}
    result, _ = session.request_json({"op": "qa_related_activity", "args": {"source": source}},
                                     registration=registration)
    qa.require(result == {"status": "found", "target": source, "reason": "current_status"},
               "Related activity did not resolve the catalog check to its current status")
    qa.require(request("latest") is None, "Related activity created an Assistant exchange")
    return result


def verify_companion(app, manifest_sha256=None):
    binary = qa.embedded.resolve_companion_binary(app=app)
    manifest_path = (
        app / "Contents/Resources/fleetworks-manifest.json"
        if binary.parent.name == "MacOS"
        else app / "share/fleetworks/fleetworks-manifest.json"
    )
    qa.require(binary.resolve() == binary and manifest_path.resolve() == manifest_path,
               "Packaged companion and manifest must use unlinked paths")
    descriptor = os.open(manifest_path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(descriptor, "rb") as source:
        info = os.fstat(source.fileno())
        qa.require(stat.S_ISREG(info.st_mode) and 0 < info.st_size <= MAX_APP_MANIFEST_BYTES,
                   "App manifest must be a bounded regular file")
        raw = source.read(MAX_APP_MANIFEST_BYTES + 1)
    qa.require(len(raw) <= MAX_APP_MANIFEST_BYTES, "App manifest exceeds its size bound")
    if manifest_sha256 is not None:
        qa.require(pack.is_digest(manifest_sha256) and hashlib.sha256(raw).hexdigest() == manifest_sha256,
                   "App manifest SHA-256 does not match the candidate receipt")
    manifest = json.loads(raw, object_pairs_hook=pack.unique_pairs)
    qa.require(isinstance(manifest, dict) and isinstance(manifest.get("revision"), str)
               and type(manifest.get("dirty")) is bool, "Expected an app manifest with revision metadata")
    target = manifest.get("target")
    machine = native_platform.ARCHITECTURES.get(platform.machine().lower())
    targets = {"Darwin": native_platform.DARWIN_NATIVE_TARGETS, "Linux": native_platform.LINUX_NATIVE_TARGETS}
    qa.require(isinstance(target, str) and machine is not None
               and targets.get(platform.system(), {}).get(target) == machine,
               "App manifest target does not match the benchmark host")
    files = manifest.get("files")
    expected = files.get(binary.relative_to(app).as_posix()) if isinstance(files, dict) else None
    qa.require(pack.is_digest(expected), "App manifest lacks a companion SHA-256")
    digest = pack.sha256(binary)
    qa.require(digest == expected, "Companion SHA-256 does not match the app manifest")
    return binary, manifest, digest


def process_high_water_rss_bytes(pid):
    try:
        status = Path(f"/proc/{pid}/status").read_text(encoding="utf-8")
    except OSError:
        return None
    peak = re.search(r"^VmHWM:\s+([0-9]+) kB$", status, re.M)
    return int(peak[1]) * 1024 if peak else None


def run_iteration(args, binary, target, profile_overrides):
    with tempfile.TemporaryDirectory(prefix="fleetworks-workstation-bench-") as temporary:
        root = Path(temporary).resolve()
        state = root / "state"
        state.mkdir(mode=0o700)
        prepare_pack(args, state, target)
        memory_limit = qa.FIXTURE_MODEL_MEMORY_MIB
        installation_marker = secrets.token_hex(32)
        log_filter = "info,argos_api_host::local_ipc::embedded=debug"
        with ExitStack() as initial_session:
            session, registration, request = initial_session.enter_context(
                qa.embedded_qa_session(
                    binary, state, qa_memory_mib=memory_limit, isolated_root=root,
                    installation_marker=installation_marker, inference_profile=profile_overrides or None,
                    log_filter=log_filter,
                )
            )
            context = qa.authorize(registration)
            defaults = request("settings")
            qa.require(defaults["generator"]["preference"] == "gpt2_small" and "decision" not in defaults,
                       "Fresh Assistant settings must select GPT-2 Small")
            oracle = observe_oracle(session, registration)
            started = time.monotonic()
            update = {"context": context, "expected_revision": defaults["revision"], "enabled": True}
            model = pack.DEFAULT_CHAT_MODEL
            request("settings", update)
            settings = qa.until(lambda: request("settings"), lambda value: value["phase"] in {"ready", "unavailable"},
                                "The generator did not settle", timeout=110)
            generator = settings["generator"]
            qa.require(generator["preference"] == model.replace("-", "_") and settings["phase"] == "ready"
                       and generator["effective"] == model,
                       f"The selected model did not warm a verified worker ({settings.get('availability_reason')})")
            warm_ms = round(1000 * (time.monotonic() - started), 1)
            related_activity = check_related_activity(session, registration, request)
            guided = settings.get("supports_guided_inbox", False)
            if guided:
                request("turns", {"request_id": "workstation-bench-general-free-text",
                                  "context": context, "thread": qa.GENERAL_THREAD,
                                  "question": "What is 5 * 5?"}, expected=400)
            warmup_completed = 0
            for warmup in range(args.warmup_turns):
                turn, timings, admitted = read_turn(request, context, f"warmup-{warmup}", "Hi!")
                warmup_row = result_row((f"warmup-{warmup}", "Hi!", "greeting"), turn, timings, admitted, {}, None)
                warmup_completed += int(warmup_row["route_passed"] and warmup_row["checks_passed"]
                                        and not warmup_row["style_issues"] and admitted
                                        and warmup_row["effective_model"] == model)
            previous_memory = None
            previous_job_reading = None
            job = None
            pause_log = None
            paused_scope = None
            paused_turns = []
            rows = []
            peak_rss = None
            for case in CASES:
                key, question, kind = case
                case_oracle = oracle
                source = None
                thread = qa.GENERAL_THREAD if key.startswith("general-") else None
                starter = {"general-resource-pressure": "resources",
                           "general-running-jobs": "running-jobs"}.get(key)
                submission = qa.general_question(guided and starter is not None, starter, question)
                shortcut = key.endswith("-shortcut")
                previous_reading = previous_memory
                if key == "job-progress":
                    job = seed_actor_fixture(session, registration)
                    source = {"kind": "job", "id": job["id"]}
                elif key == "paused-job-details-shortcut":
                    job, pause_log = paused_seed_fixture(session, registration)
                    source = {"kind": "job", "id": job["id"]}
                    paused_scope = qa.source_thread(source, "workstation-bench-paused-seed" if guided else None)
                    opened = request("open_thread", qa.source_thread_open_payload(paused_scope))
                    qa.require(opened["scope"] == paused_scope, "The paused seed opened the wrong thread")
                    thread = paused_scope
                elif key in {"job-progress-reattached", "paused-job-notification-shortcut", "paused-job-logs"}:
                    source = paused_scope["source"]
                    thread = paused_scope
                elif key == "paused-job-greeting":
                    source = paused_scope["source"]
                if kind in {"job_progress", "job_logs", "job_notification"}:
                    case_oracle = {**oracle, "job": job, "pause_log": pause_log}
                    previous_reading = previous_job_reading
                if kind in {"catalog", "overview", "blockers"}:
                    case_oracle = {**oracle, "checks": observe_readiness(session, registration)}
                    if kind == "overview":
                        qa.require(case_oracle["checks"]["actor_catalog"] == "not_ready"
                                   and case_oracle["checks"]["gateway"] == "ready",
                                   "The mixed overview must run before the catalog blocker is seeded")
                notification = source is not None and (thread is None or kind == "job_notification")
                turn, timings, admitted_to_worker = read_turn(
                    request, context, key, source=source, thread=thread, shortcut=shortcut,
                    job_notification=notification, **submission,
                )
                if kind in {"catalog", "overview", "blockers"}:
                    case_oracle["checks_after"] = observe_readiness(session, registration)
                row = result_row(case, turn, timings, admitted_to_worker, case_oracle, previous_reading)
                row["submission"] = {
                    "question": submission["question"], "starter": submission.get("starter"),
                    "source_kind": source["kind"] if source is not None else None,
                    "thread_kind": thread["kind"] if thread is not None else None,
                    "shortcut": shortcut, "job_notification": notification,
                }
                if thread is not None:
                    row["thread"] = turn.get("thread")
                    if row["thread"] != thread:
                        row["errors"].append("the answer did not belong to the submitted thread")
                    if shortcut or thread == qa.GENERAL_THREAD:
                        row["next_routes"] = turn.get("next_routes")
                        routes_required = thread != qa.GENERAL_THREAD or not guided
                        if (routes_required or row["next_routes"]) and not qa.has_scoped_next_routes(turn, thread):
                            row["errors"].append("the offered prompts did not match the answer's scope")
                        if guided and thread == qa.GENERAL_THREAD and any(
                            route["prompt"] == turn["question"] for route in row["next_routes"] or ()
                        ):
                            row["errors"].append("General suggested the question it just answered")
                    if thread == qa.GENERAL_THREAD and turn.get("used_previous_exchange"):
                        row["errors"].append("General reused another turn")
                    if thread == paused_scope:
                        paused_turns.insert(0, qa.archived_turn(turn))
                    if kind == "job_logs":
                        row["job_log_id"] = pause_log["id"]
                        archived = request("thread_history", paused_scope)
                        if archived != paused_turns:
                            row["errors"].append("the saved job thread changed one of its replies or citations")
                    row["checks_passed"] = not row["errors"]
                rows.append(row)
                if key in {"memory", "memory-follow-up"}:
                    previous_memory = next((finding for finding in turn["findings"]
                                            if finding["source"] == {"kind": "host_metric", "id": "memory"}
                                            and metric_matches(finding)), None)
                if kind == "job_progress":
                    previous_job_reading = next((finding for finding in turn["findings"]
                                                 if finding["source"] == {"kind": "job", "id": job["id"]}), None)
                if platform.system() == "Linux":
                    workers = qa.embedded_tree(session.proc.pid)
                    if len(workers) == 1 and (sample := process_high_water_rss_bytes(workers[0])) is not None:
                        peak_rss = max(peak_rss or 0, sample)
                print(f"{key}: {row['route']}, {row['terminal_ms']:.1f} ms, checks={'pass' if row['checks_passed'] else 'fail'}",
                      file=sys.stderr, flush=True)
            retained = request("history")
            transport = session.transport_attestation
            workers = qa.embedded_tree(session.proc.pid)
            rss = qa.embedded.read_process_rss_bytes(workers[0]) if len(workers) == 1 else None
            initial_shutdown = "checkpointed"
            try:
                initial_session.close()
            except (TimeoutError, subprocess.TimeoutExpired):
                initial_shutdown = "timed_out"

        report = {
            "transport": transport, "generator": generator, "related_activity": related_activity,
            "operator_memory_limit_mib": memory_limit, "warmup_ms": warm_ms,
            "warmup_completed": warmup_completed, "worker_rss_bytes": rss,
            "worker_peak_rss_bytes": peak_rss, "oracle": oracle, "retained_turns": len(retained),
            "cases": rows, "initial_shutdown": initial_shutdown,
        }
        if initial_shutdown == "timed_out":
            return {**report, "paused_job_thread_survived_restart": False, "restart_shutdown": "not_attempted"}

        restart_root = root / "restart"
        restart_root.mkdir(mode=0o700)
        restart_verified = False
        restart_shutdown = "checkpointed"
        try:
            with qa.embedded_qa_session(binary, state, qa_memory_mib=memory_limit,
                                        isolated_root=restart_root, installation_marker=installation_marker,
                                        inference_profile=profile_overrides or None, log_filter=log_filter,
                                        shutdown_timeout=RESTART_SHUTDOWN_TIMEOUT_SECONDS,
                                        ) as (_, reopened, request):
                qa.require(qa.authorize(reopened) == context,
                           "The benchmark restart did not recover the registration")
                qa.ready_model(request, model)
                reopened_turns = request("thread_history", paused_scope)
                qa.require(reopened_turns == archived,
                           "The paused job thread did not retain its scoped replies after restart")
                restart_verified = True
        except (TimeoutError, subprocess.TimeoutExpired):
            if not restart_verified:
                raise
            restart_shutdown = "timed_out"

    return {**report, "paused_job_thread_survived_restart": restart_verified, "restart_shutdown": restart_shutdown}


def p95(samples):
    ordered = sorted(samples)
    return ordered[math.ceil(0.95 * len(ordered)) - 1] if ordered else None


def summarize(rows):
    generated = [row for row in rows if row["route"] == "generated_reply"]
    verified = [row for row in generated if row["checks_passed"] and not row["style_issues"]]
    expected_generation = [row for row in rows if row["expected_route"] == "generated_reply"]
    first_text = [row["first_answer_text_ms"] for row in generated if row["first_answer_text_ms"] is not None]
    return {
        "checks_passed": sum(row["checks_passed"] for row in rows), "cases": len(rows),
        "expected_route_passed": sum(row["route_passed"] for row in rows),
        "sequential_admission_busy": sum(row["state"] == "admission_busy" for row in rows),
        "expected_generated": len(expected_generation),
        "worker_admitted_for_generation": sum(row["admitted_to_worker"] for row in expected_generation),
        "verified_generated": sum(row["expected_route"] == "generated_reply" for row in verified),
        "verified_operational_model_replies": sum(row["subject"] != "greeting" for row in verified),
        "verified_conversational_model_replies": sum(row["subject"] == "greeting" for row in verified),
        "generated_checks_passed": sum(row["checks_passed"] for row in generated),
        "generated_without_style_issues": sum(not row["style_issues"] for row in generated),
        "missed_corrections": sum(row["case"] == "correction" and not row["checks_passed"] for row in rows),
        "unsupported_claim_cases": sum(
            any(error in ("published reply differs from its complete cited passages",
                          "greeting made a workstation claim without evidence",
                          "standalone greeting included job or workstation details") for error in row["errors"])
            for row in generated
        ),
        "median_first_answer_text_ms": statistics.median(first_text) if first_text else None,
        "p95_first_answer_text_ms": p95(first_text),
        "median_generated_ms": statistics.median(row["terminal_ms"] for row in generated) if generated else None,
        "p95_generated_ms": p95(row["terminal_ms"] for row in generated),
    }


def benchmark(args):
    app = args.app.expanduser().resolve()
    binary, manifest, digest = verify_companion(app)
    overrides = json.loads(args.inference_profile.read_text()) if args.inference_profile else {}
    profile = qa.checked_inference_profile(overrides)
    runs = []
    for iteration in range(1, args.iterations + 1):
        run = run_iteration(args, binary, manifest["target"], overrides)
        for row in run["cases"]:
            row["iteration"] = iteration
        runs.append(run)
    rows = [row for run in runs for row in run["cases"]]
    evidence = {key: value for key, value in runs[0].items() if key != "cases"}
    if len(runs) > 1:
        evidence = {"iterations": [{key: value for key, value in run.items() if key != "cases"} for run in runs]}
    return {"app_revision": manifest["revision"], "app_dirty": manifest["dirty"], "target": manifest["target"],
            "companion_sha256": digest,
            "host": {"system": platform.system(), "release": platform.release(), "arch": platform.machine()},
            "pack_manifest_sha256": args.manifest_sha256, "warmup_turns": args.warmup_turns,
            "inference_profile_override": overrides or None,
            "inference_profile": profile, "writing_output_max_tokens": qa.WRITING_OUTPUT_TOKENS,
            **evidence, "summary": summarize(rows), "cases": rows}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, required=True, help="Path to the packaged Fleetworks app with companion")
    parser.add_argument("--pack-dir", type=Path, required=True, help="Read-only directory of the verified GPT-2 Small pack")
    parser.add_argument("--manifest-sha256", required=True, help="The manifest SHA-256 from the trusted pack receipt")
    parser.add_argument("--inference-profile", type=Path, help="JSON token budget overrides for the isolated GPT-2 companion")
    parser.add_argument("--warmup-turns", type=int, choices=range(MAX_WARMUP_TURNS + 1), default=0,
                        help="Unmeasured greetings before each measured iteration")
    parser.add_argument("--iterations", type=int, choices=range(1, MAX_ITERATIONS + 1), default=1,
                        help="Number of independently registered benchmark runs")
    parser.add_argument("--fail-on-error", action="store_true",
                        help="Exit nonzero on a factual, route, or reply-style failure")
    args = parser.parse_args()
    try:
        result = benchmark(args)
        print(json.dumps(result, indent=2))
    except (KeyError, OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"fleetworks-workstation-bench: {error}\n")
    runs = result.get("iterations", [result])
    if any(run.get("initial_shutdown") == "timed_out" for run in runs):
        parser.exit(1, "fleetworks-workstation-bench: first companion shutdown timed out before restart\n")
    if any(run["restart_shutdown"] == "timed_out" for run in runs):
        parser.exit(1, "fleetworks-workstation-bench: restarted companion shutdown timed out\n")
    if args.fail_on_error and any(
        not row["checks_passed"] or not row["route_passed"] or row["style_issues"] for row in result["cases"]
    ):
        parser.exit(1, "fleetworks-workstation-bench: one or more cases failed\n")


if __name__ == "__main__":
    main()
