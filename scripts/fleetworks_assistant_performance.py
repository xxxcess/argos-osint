#!/usr/bin/env python3
"""Measure the bundled Assistant through a clean native candidate's Embedded IPC."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, contextmanager
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import tempfile
from threading import Barrier
import time

import fleetworks_candidate as candidate
import fleetworks_workstation_bench as bench


qa = bench.qa
pack = bench.pack
MODEL = pack.DEFAULT_CHAT_MODEL
QUESTION = "What is the current workstation status?"
POLL_SECONDS = 0.05


def verify_bundle(args):
    app = args.app.expanduser().resolve()
    qa.require(pack.is_digest(args.app_manifest_sha256), "Expected a trusted app manifest SHA-256")
    qa.require(re.fullmatch(r"[0-9a-f]{40}", args.revision), "Expected the full candidate revision")
    binary, manifest, digest = bench.verify_companion(app, args.app_manifest_sha256)
    qa.require(not manifest["dirty"] and manifest["revision"] == args.revision,
               "Expected the clean candidate at the declared revision")
    target = manifest["target"]
    bundle = manifest.get("inbox_qa_pack")
    relative = candidate._inbox_pack_path(target)
    qa.require(isinstance(bundle, dict) and bundle.get("relative_path") == relative
               and bundle.get("model_target") == MODEL,
               "Expected the native candidate's bundled GPT-2 Small pack")
    pack_manifest = bundle.get("manifest_sha256")
    root = app / relative
    qa.require(root.resolve() == root and manifest["files"].get(f"{relative}/{pack.MANIFEST}") == pack_manifest,
               "The bundled pack path or pinned manifest differs from the app inventory")
    verified = pack.verify_directory(root, target, pack_manifest)
    worker_digest = verified["files"][pack.WORKER]
    qa.require(pack.model_for_pack(verified) == MODEL
               and manifest["files"].get(f"{relative}/{pack.WORKER}") == worker_digest,
               "The bundled model or pinned worker differs from the app inventory")
    return binary, root / pack.WORKER, {
        "revision": manifest["revision"], "target": target, "companion_sha256": digest,
        "app_manifest_sha256": args.app_manifest_sha256, "pack_manifest_sha256": pack_manifest,
        "worker_sha256": worker_digest, "model_revision": verified["model_revision"],
    }


@contextmanager
def cpu_budget(cpus):
    if cpus is None:
        yield
        return
    original = os.sched_getaffinity(0)
    qa.require(cpus <= original, "The requested CPUs are outside the runner's available affinity")
    os.sched_setaffinity(0, cpus)
    try:
        qa.require(os.sched_getaffinity(0) == cpus, "The runner did not receive the requested CPU affinity")
        yield
    finally:
        os.sched_setaffinity(0, original)


def verify_affinity(cpus, pids):
    if cpus is not None:
        for pid in pids:
            qa.require(os.sched_getaffinity(pid) == cpus, "A measured process escaped the fixed CPU budget")


@contextmanager
def fresh_companion(binary):
    with tempfile.TemporaryDirectory(prefix="fleetworks-assistant-performance-") as temporary:
        root = Path(temporary).resolve()
        state = root / "state"
        state.mkdir(mode=0o700)
        with qa.embedded_qa_session(binary, state, isolated_root=root,
                                    qa_memory_mib=qa.FIXTURE_MODEL_MEMORY_MIB,
                                    shutdown_timeout=bench.RESTART_SHUTDOWN_TIMEOUT_SECONDS) as current:
            yield current


def activate(request, context):
    before = request("settings")
    qa.require(not before["enabled"] and before["phase"] == "off"
               and before["generator"]["preference"] == "gpt2_small",
               "Expected a fresh companion with its default Assistant disabled")
    started = time.monotonic()
    request("settings", {"context": context, "expected_revision": before["revision"], "enabled": True})
    settled = qa.until(lambda: request("settings"), lambda value: value["phase"] in {"ready", "unavailable"},
                       "The Assistant activation did not settle", timeout=110, interval=POLL_SECONDS)
    return settled, 1000 * (time.monotonic() - started)


def measure_turn(request, context, case):
    started = time.monotonic()
    turn, timings, admitted = bench.read_turn(request, context, case, QUESTION)
    finished = time.monotonic()
    usage = turn.get("context") or {}
    trace = turn.get("thinking_trace") or {}
    model = turn.get("model_target")
    thinking_tokens = trace.get("output_tokens") or 0
    writing_tokens = turn.get("writing_output_tokens") or 0
    generated = (admitted and turn["state"] == "answered" and model == MODEL and bool(turn.get("reply"))
                 and usage.get("model_windows", 0) > 0 and timings["first_answer_text_ms"] is not None
                 and bool(trace.get("text")) and 0 < thinking_tokens <= qa.DEFAULT_INFERENCE_PROFILE["trace_max"]
                 and 0 < writing_tokens <= qa.WRITING_OUTPUT_TOKENS)
    return {"state": turn["state"], "effective_model": model, "generated": generated,
            "model_windows": usage.get("model_windows", 0), "thinking_output_tokens": thinking_tokens,
            "writing_output_tokens": writing_tokens, **timings}, (started, finished)


def summarize(rows):
    generated = [row for row in rows if row["generated"]]
    return {
        "submitted": len(rows), "generated_by_default": len(generated),
        "states": {state: sum(row["state"] == state for row in rows) for state in sorted({row["state"] for row in rows})},
        "p95_terminal_ms": bench.p95(row["terminal_ms"] for row in generated),
        "p95_first_answer_text_ms": bench.p95(row["first_answer_text_ms"] for row in generated),
    }


def max_sample(samples):
    available = [sample for sample in samples if sample is not None]
    return max(available, default=None)


def rss_sample(pids):
    return {key: qa.embedded.read_process_rss_bytes(pid) for key, pid in pids.items()}


def memory_evidence(pids, samples):
    linux = platform.system() == "Linux"
    evidence = {
        key: {
            "max_sampled_bytes": max_sample([sample[key] for sample in samples]),
            "lifetime_high_water_bytes": bench.process_high_water_rss_bytes(pid) if linux else None,
        } for key, pid in pids.items()
    }
    qa.require(all(values["lifetime_high_water_bytes" if linux else "max_sampled_bytes"] is not None
                   for values in evidence.values()), "RSS could not be observed for a measured process")
    return evidence


def turn_overlap_ms(intervals):
    return 1000 * max(0, min(end for _, end in intervals) - max(start for start, _ in intervals))


def measure_phase(binary, worker_path, cpus, count, sessions):
    with ExitStack() as stack:
        workloads = []
        for current in range(sessions):
            session, registration, request = stack.enter_context(fresh_companion(binary))
            context = qa.authorize(registration)
            companion_pid = session.proc.pid
            qa.require(not qa.embedded_tree(companion_pid), "A worker was running before cold activation")
            verify_affinity(cpus, [companion_pid])
            settled, cold_ms = activate(request, context)
            qa.require(settled["phase"] == "ready" and settled["generator"]["effective"] == MODEL,
                       f"Default Assistant activation settled as {settled.get('availability_reason')}")
            pids = qa.embedded_tree(companion_pid, worker_path=worker_path)
            qa.require(len(pids) == 1, "The candidate did not launch exactly one bundled Assistant worker")
            processes = {"companion": companion_pid, "worker": pids[0]}
            verify_affinity(cpus, processes.values())
            work = {
                "request": request, "context": context, "processes": processes, "cold_load_ms": cold_ms,
                "rss_samples": [rss_sample(processes)], "transport": session.transport_attestation, "rows": [],
            }
            warmup, _ = measure_turn(request, context, f"warmup-{current}")
            qa.require(warmup["generated"], "A warmup question did not use the default Assistant")
            work["rss_samples"].append(rss_sample(processes))
            workloads.append(work)

        overlaps = []
        if sessions == 1:
            work = workloads[0]
            for index in range(count):
                row, _ = measure_turn(work["request"], work["context"], f"performance-{index}")
                work["rows"].append(row)
                work["rss_samples"].append(rss_sample(work["processes"]))
        else:
            def paired_turn(work, index, leader, barrier):
                barrier.wait(timeout=10)
                return measure_turn(work["request"], work["context"], f"performance-{index}-{leader}")

            with ThreadPoolExecutor(max_workers=sessions) as pool:
                for index in range(count):
                    barrier = Barrier(sessions)
                    turns = [pool.submit(paired_turn, work, index, lane, barrier)
                             for lane, work in enumerate(workloads)]
                    results = [turn.result() for turn in turns]
                    overlaps.append(turn_overlap_ms([interval for _, interval in results]))
                    for work, (row, _) in zip(workloads, results):
                        work["rows"].append(row)
                        work["rss_samples"].append(rss_sample(work["processes"]))

        rows = [row for work in workloads for row in work["rows"]]
        evidence = []
        for work in workloads:
            processes = work["processes"]
            qa.require(qa.embedded_tree(processes["companion"], worker_path=worker_path) == [processes["worker"]],
                       "The worker changed during the benchmark")
            verify_affinity(cpus, processes.values())
            evidence.append({"cold_load_ms": work["cold_load_ms"], "transport": work["transport"],
                             "rss": memory_evidence(processes, work["rss_samples"]), "rows": work["rows"]})
        return {"summary": summarize(rows), "sessions": evidence, "paired_request_overlap_ms": overlaps}


def measure_missing_pack(binary, digest, cpus, count):
    with tempfile.TemporaryDirectory(prefix="fleetworks-assistant-standalone-") as temporary:
        # The Linux smoke uses the same standalone layout to exercise a missing bundled pack.
        standalone = Path(temporary).resolve() / "companion"
        shutil.copyfile(binary, standalone)
        standalone.chmod(0o700)
        qa.require(pack.sha256(standalone) == digest, "Standalone companion SHA-256 changed")
        with fresh_companion(standalone) as (session, registration, request):
            context = qa.authorize(registration)
            companion_pid = session.proc.pid
            verify_affinity(cpus, [companion_pid])
            settled, cold_ms = activate(request, context)
            reason = settled.get("availability_reason")
            qa.require(settled["phase"] == "unavailable" and reason == "pack_missing"
                       and settled["generator"]["effective"] is None,
                       "The unprovisioned companion did not fail closed on its missing pack")
            timings = []
            for index in range(count):
                started = time.monotonic()
                request("turns", {"request_id": f"performance-missing-{index}",
                                  "context": context, "question": QUESTION}, expected=503)
                timings.append(1000 * (time.monotonic() - started))
            qa.require(request("latest") is None and request("threads") == []
                       and not qa.embedded_tree(companion_pid),
                       "The missing-pack path retained a turn, attached a thread or launched a worker")
            processes = {"companion": companion_pid}
            return {"availability_reason": reason, "activation_until_unavailable_ms": cold_ms,
                    "rejection_status": 503, "rejection_p95_ms": bench.p95(timings), "rejection_ms": timings,
                    "rss": memory_evidence(processes, [rss_sample(processes)])}


def benchmark(args):
    linux = platform.system() == "Linux"
    qa.require(not linux or (hasattr(os, "sched_getaffinity") and hasattr(os, "sched_setaffinity")),
               "Linux scheduler affinity is unavailable")
    qa.require((args.cpu_set is not None) == linux,
               "Supply --cpu-set on Linux and omit it on macOS, where this harness cannot set a shared CPU budget")
    binary, worker, identity = verify_bundle(args)
    with cpu_budget(args.cpu_set):
        sequential = measure_phase(binary, worker, args.cpu_set, args.samples, sessions=1)
        concurrent = (measure_phase(binary, worker, args.cpu_set, args.samples, sessions=2) if linux else None)
        missing_pack = (measure_missing_pack(binary, identity["companion_sha256"], args.cpu_set, args.samples)
                        if linux else None)
    return {
        **identity, "model": MODEL, "workload": QUESTION, "warmup_turns_per_session": 1,
        "operator_memory_limit_mib": qa.FIXTURE_MODEL_MEMORY_MIB,
        "inference_profile": qa.DEFAULT_INFERENCE_PROFILE, "writing_output_max_tokens": qa.WRITING_OUTPUT_TOKENS,
        "worker_cpu_threads_per_model": 1,  # Runtime default in the smoke's clean child environment.
        "shared_cpu_affinity": sorted(args.cpu_set) if args.cpu_set is not None else None,
        "host": {"system": platform.system(), "release": platform.release(), "arch": platform.machine()},
        "cold_load_observation": {"from": "settings_enable", "to": "first_ready_settings",
                                  "poll_interval_ms": POLL_SECONDS * 1000,
                                  "filesystem_cache": "bundle_verified_before_sampling"},
        "sequential": sequential,
        "concurrent": concurrent,
        "missing_pack_fail_closed": missing_pack,
    }


def parse_cpu_set(value):
    pieces = value.split(",")
    if any(not item.isascii() or not item.isdecimal() for item in pieces):
        raise argparse.ArgumentTypeError("expected comma-separated logical CPU IDs, for example 2,3")
    result = {int(item) for item in pieces}
    if len(result) != len(pieces):
        raise argparse.ArgumentTypeError("CPU IDs must be unique")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", required=True, type=Path)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--app-manifest-sha256", required=True)
    parser.add_argument("--cpu-set", type=parse_cpu_set, help="Shared Linux logical CPU IDs, e.g. 2,3")
    parser.add_argument("--samples", type=int, choices=range(20, 101), default=20,
                        metavar="20..100", help="Number of warm turns per companion")
    args = parser.parse_args()
    try:
        report = benchmark(args)
        print(json.dumps(report, indent=2, allow_nan=False))
    except (KeyError, OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"fleetworks-assistant-performance: {error}\n")
    for phase in (report["sequential"], report["concurrent"]):
        if phase and phase["summary"]["generated_by_default"] != phase["summary"]["submitted"]:
            parser.exit(1, "fleetworks-assistant-performance: some warm turns did not use the default model\n")
    concurrent = report["concurrent"]
    if concurrent and not all(concurrent["paired_request_overlap_ms"]):
        parser.exit(1, "fleetworks-assistant-performance: some paired requests did not overlap\n")


if __name__ == "__main__":
    main()
