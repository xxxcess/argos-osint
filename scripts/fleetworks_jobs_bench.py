#!/usr/bin/env python3
"""Replay the JOB-4 SQLite store test on two pinned revisions on one Linux host.

Example:
  python3 scripts/fleetworks_jobs_bench.py --baseline NIGHTLY_SHA \
      --candidate CANDIDATE_SHA --storage 'local NVMe, ext4' \
      --instrument-missing-baseline > job4.json

Use full Git SHAs and an idle host. The optional reporting patch only prints
already measured latencies in the isolated Nightly input. The report identifies
this as instrumented replay evidence. The workload exercises the SQLite Jobs
store directly. Production scheduling through SurrealDB is outside its scope.
"""

import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import statistics
import subprocess
import sys
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[1]
CRATE = Path("crates/fleetworks-jobs")
FIXTURE = CRATE / "tests/reliability.rs"
TEST_NAME = "job_4_fixed_concurrency_dispatch_metrics_and_restart_pagination_reconciliation"
BUILD_ARGS = (
    "test", "--locked", "-p", "fleetworks-jobs", "--test", "reliability",
    "--no-run", "--message-format=json",
)
TEST_ARGS = (TEST_NAME, "--exact", "--nocapture", "--test-threads=1")
BUILD_ENV = {"CARGO_PROFILE_TEST_DEBUG": "0", "CARGO_INCREMENTAL": "0"}
BUILD_ENV_KEYS = ("BINDGEN_EXTRA_CLANG_ARGS", "CARGO_BUILD_JOBS", "ROCKSDB_STATIC")
WARMUPS_PER_REVISION = 1
RUNS_PER_REVISION = 5
MIN_SAMPLES = 100

REPORT_RANK = (
    "    // Report nearest-rank p95 but retain the original stricter latency guards.\n"
    "    let rank = (dispatch.len() * 95).div_ceil(100) - 1;\n"
)
REPORT_PRINT = """    eprintln!(
        "JOB-4 concurrency={CONCURRENCY} samples={} dispatch_p95_us={} queue_wait_p95_us={}",
        dispatch.len(),
        dispatch[rank],
        queue_wait[rank]
    );
"""
GUARD_RANK = "    let p95_idx = (dispatch.len() * 95) / 100;\n"
REPORT_BLOCK = REPORT_RANK + GUARD_RANK + REPORT_PRINT
METRICS = ("dispatch_p95_us", "queue_wait_p95_us")
RUN_ORDER = tuple(
    (phase, number, role)
    for phase, count in (("warmup", WARMUPS_PER_REVISION), ("measured", RUNS_PER_REVISION))
    for number in range(1, count + 1)
    for role in ("baseline", "candidate")
)
RESULT_PATTERN = re.compile(
    rf"^(?:test {TEST_NAME} \.\.\. )?"
    r"JOB-4 concurrency=(\d+) samples=(\d+) dispatch_p95_us=(\d+) queue_wait_p95_us=(\d+)$",
    re.MULTILINE,
)

# A fresh wrapper process gives each timed executable its own child CPU time
# and peak RSS. Cargo builds run before this process and are outside its totals.
RUNNER = """\
import json
import resource
import subprocess
import sys
import time

started = time.monotonic()
try:
    result = subprocess.run(sys.argv[1:], stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, timeout=120, check=False)
    returncode = result.returncode
    output = result.stdout
except subprocess.TimeoutExpired as error:
    returncode = None
    output = error.output or b""

usage = resource.getrusage(resource.RUSAGE_CHILDREN)
print(json.dumps({
    "returncode": returncode,
    "output": output.decode("utf-8", errors="replace"),
    "wall_seconds": time.monotonic() - started,
    "cpu_seconds": usage.ru_utime + usage.ru_stime,
    "peak_rss_bytes": usage.ru_maxrss * 1024,
    "filesystem_read_bytes": usage.ru_inblock * 512,
    "filesystem_written_bytes": usage.ru_oublock * 512,
}))
"""


def sha256(content):
    return hashlib.sha256(content).hexdigest()


def file_sha256(path):
    with path.open("rb") as contents:
        return hashlib.file_digest(contents, "sha256").hexdigest()


def git(*args):
    return subprocess.check_output(["git", "-C", str(ROOT), *args])


def export_revision(revision, dest):
    if git("rev-parse", "--verify", f"{revision}^{{commit}}").decode().strip() != revision:
        raise ValueError(f"{revision} does not identify a Git commit")
    with tempfile.TemporaryFile() as archive:
        subprocess.run(["git", "-C", str(ROOT), "archive", revision], stdout=archive, check=True)
        archive.seek(0)
        with tarfile.open(fileobj=archive) as source:
            source.extractall(dest, filter="data")


def fixture_contract(source):
    test_start = source.index(f"async fn {TEST_NAME}(")
    test_end = source.index("\n}\n", test_start) + len("\n}\n")
    helpers_start = source.index("async fn exec(")
    helpers_end = source.index("/// JOB-2:", helpers_start)
    workload = source[test_start:test_end]
    # Require the same runtime flavor as well as the same measured loop.
    if not source[:test_start].endswith("#[tokio::test]\n"):
        raise ValueError("JOB-4 must use the default single-thread Tokio runtime")
    return source[helpers_start:helpers_end] + workload.replace(REPORT_BLOCK, GUARD_RANK)


def prepare_fixtures(baseline, candidate, instrument_missing):
    if fixture_contract(baseline) != fixture_contract(candidate):
        raise ValueError("JOB-4 workload, helpers or reconciliation assertions differ across revisions")
    if candidate.count(REPORT_BLOCK) != 1:
        raise ValueError("candidate needs the JOB-4 nearest-rank p95 report")
    if baseline.count(REPORT_BLOCK) == 1:
        return baseline, "source_replay_with_committed_reporting"
    if not instrument_missing:
        raise ValueError("Nightly lacks p95 reporting. Use --instrument-missing-baseline for an instrumented replay")
    if baseline.count(GUARD_RANK) != 1:
        raise ValueError("cannot identify the Nightly JOB-4 reporting location")
    patched = baseline.replace(GUARD_RANK, REPORT_BLOCK)
    return patched, "instrumented_source_replay"


def build(checkout, destination, target_dir, env):
    target_dir.mkdir(parents=True, exist_ok=True)
    (checkout / "target").mkdir(exist_ok=True)
    (checkout / "target/agents").symlink_to(target_dir, target_is_directory=True)
    # Git archive preserves historical mtimes. Refresh this crate's inputs so
    # Cargo cannot reuse the other revision's library or test from the cache.
    for path in (checkout / CRATE).rglob("*"):
        if path.is_file():
            path.touch()
    command = [sys.executable, "scripts/agent_cargo.py", *BUILD_ARGS]
    result = subprocess.run(command, cwd=checkout, env=env, stdout=subprocess.PIPE, check=True)
    executables = []
    for line in result.stdout.splitlines():
        message = json.loads(line)
        if (message.get("reason") == "compiler-artifact"
                and message["target"]["name"] == "reliability"
                and "test" in message["target"]["kind"]
                and message.get("executable")):
            if message["fresh"]:
                raise ValueError("Cargo reused a reliability executable from the cache")
            executables.append(message["executable"])
    if len(executables) != 1:
        raise ValueError(f"expected one reliability test executable, got {len(executables)}")
    # A later build with the same Cargo target directory can replace this path.
    shutil.copy2(executables[0], destination)
    return command


def read_metrics(output):
    matches = RESULT_PATTERN.findall(output)
    if (len(matches) != 1 or "running 1 test" not in output.splitlines()
            or not re.search(r"^test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured;",
                             output, re.MULTILINE)):
        raise ValueError("expected a single JOB-4 metric row and one passing test")
    concurrency, samples, dispatch, queue_wait = map(int, matches[0])
    if concurrency < 1 or samples < MIN_SAMPLES or min(dispatch, queue_wait) < 1:
        raise ValueError("invalid JOB-4 concurrency, sample count or p95")
    return dict(zip(("concurrency", "samples", *METRICS), (concurrency, samples, dispatch, queue_wait)))


def run_test(binary, temp, env):
    command = [sys.executable, "-c", RUNNER, str(binary), *TEST_ARGS]
    result = subprocess.check_output(command, cwd=temp, env={**env, "TMPDIR": str(temp)})
    receipt = json.loads(result)
    try:
        if receipt["returncode"] != 0:
            raise ValueError(f"JOB-4 executable failed with exit {receipt['returncode']}")
        receipt.update(read_metrics(receipt["output"]))
    except ValueError as error:
        receipt["error"] = str(error)
    return receipt


def compare(runs):
    if tuple((run["phase"], run["number"], run["role"]) for run in runs) != RUN_ORDER:
        raise ValueError("expected one warmup and five alternating measured runs per revision")
    if any("error" in run for run in runs):
        raise ValueError("at least one JOB-4 execution failed")
    declarations = {(run["concurrency"], run["samples"]) for run in runs}
    if len(declarations) != 1:
        raise ValueError("concurrency and sample count must match across all JOB-4 runs")
    results = {}
    for metric in METRICS:
        medians = {
            role: statistics.median(
                run[metric] for run in runs if run["role"] == role and run["phase"] == "measured"
            )
            for role in ("baseline", "candidate")
        }
        baseline = medians["baseline"]
        candidate = medians["candidate"]
        results[metric] = {
            "baseline_median": baseline,
            "candidate_median": candidate,
            "candidate_vs_baseline_percent": (candidate - baseline) * 100 / baseline,
            "within_110_percent_of_baseline": candidate * 100 <= baseline * 110,
        }
    return results


def read_optional(path):
    try:
        return Path(path).read_text().strip()
    except OSError:
        return None


def host_details(scratch, storage):
    cpu_info = read_optional("/proc/cpuinfo") or ""
    cpu_model = re.search(r"^model name\s*:\s*(.+)$", cpu_info, re.MULTILINE)
    return {
        "os": platform.platform(),
        "architecture": platform.machine(),
        "cpu_model": cpu_model[1] if cpu_model else platform.processor(),
        "cpu_affinity": sorted(os.sched_getaffinity(0)),
        "cpu_limit": read_optional("/sys/fs/cgroup/cpu.max"),
        "ram_bytes": os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES"),
        "memory_limit": read_optional("/sys/fs/cgroup/memory.max"),
        "storage_declaration": storage,
        "scratch_filesystem_device": scratch.stat().st_dev,
    }


def benchmark(args, scratch, report):
    env = {**os.environ, **BUILD_ENV}
    env.pop("ARGOS_EMBED", None)
    env.pop("RUST_TEST_NOCAPTURE", None)
    env.pop("RUST_TEST_THREADS", None)
    report["build_environment"].update({key: env[key] for key in BUILD_ENV_KEYS if key in env})
    if env.get("ROCKSDB_LIB_DIR"):
        library = Path(env["ROCKSDB_LIB_DIR"]).resolve()
        env["ROCKSDB_LIB_DIR"] = str(library)
        report["external_rocksdb_sha256"] = {
            path.name: file_sha256(path) for path in sorted(library.glob("librocksdb.*"))
        }
    target_dir = Path(env.get("CARGO_TARGET_DIR") or scratch / "shared-target").resolve()
    checkouts = {role: scratch / role for role in ("baseline", "candidate")}
    for role, checkout in checkouts.items():
        export_revision(getattr(args, role), checkout)

    sources = {role: (checkout / FIXTURE).read_text() for role, checkout in checkouts.items()}
    patched, baseline_kind = prepare_fixtures(
        sources["baseline"], sources["candidate"], args.instrument_missing_baseline,
    )
    report["fixture_contract_sha256"] = sha256(fixture_contract(sources["candidate"]).encode())
    if patched != sources["baseline"]:
        (checkouts["baseline"] / FIXTURE).write_text(patched)

    binaries = {}
    for role, checkout in checkouts.items():
        receipt = report["revisions"][role]
        receipt.update({
            "metric_provenance": (baseline_kind if role == "baseline"
                                  else "source_replay_with_committed_reporting"),
            "fixture_original_sha256": sha256(sources[role].encode()),
            "fixture_compiled_sha256": file_sha256(checkout / FIXTURE),
            "jobs_source_tree": git("rev-parse", f"{receipt['commit']}:{CRATE}/src").decode().strip(),
            "cargo_lock_sha256": file_sha256(checkout / "Cargo.lock"),
            "toolchain": {
                tool[0]: subprocess.check_output(tool, cwd=checkout, env=env, text=True).strip()
                for tool in (("rustc", "-Vv"), ("cargo", "-V"))
            },
        })
    if report["revisions"]["baseline"]["toolchain"] != report["revisions"]["candidate"]["toolchain"]:
        raise ValueError("Rust and Cargo toolchains must match across revisions")

    for role, checkout in checkouts.items():
        binary = scratch / f"{role}-reliability"
        print(f"Building JOB-4 {role} {getattr(args, role)}", file=sys.stderr)
        command = build(checkout, binary, target_dir, env)
        report["revisions"][role].update({
            "build_command": command,
            "binary_sha256": file_sha256(binary),
        })
        binaries[role] = binary

    for phase, number, role in RUN_ORDER:
        with tempfile.TemporaryDirectory(dir=scratch) as temp:
            run = run_test(binaries[role], Path(temp), env)
        report["runs"].append({"phase": phase, "number": number, "role": role, **run})

    report["comparison"] = compare(report["runs"])
    return all(metric["within_110_percent_of_baseline"] for metric in report["comparison"].values())


def revision_sha(value):
    if not re.fullmatch(r"[a-f0-9]{40}", value):
        raise argparse.ArgumentTypeError("provide a full lowercase Git SHA")
    return value


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--baseline", required=True, type=revision_sha, help="pinned Nightly SHA")
    parser.add_argument("--candidate", required=True, type=revision_sha, help="pinned candidate SHA")
    parser.add_argument("--storage", required=True, help="storage media/filesystem declaration")
    parser.add_argument("--scratch-dir", type=Path, help="parent directory for builds and SQLite fixtures")
    parser.add_argument("--instrument-missing-baseline", action="store_true",
                        help="add reporting only after sampling in an isolated Nightly source replay")
    args = parser.parse_args(argv)
    if args.baseline == args.candidate:
        parser.error("provide distinct baseline and candidate revisions")
    if sys.platform != "linux":
        parser.error("this runner uses Linux resource accounting")
    if not args.storage.strip():
        parser.error("provide a storage declaration")

    report = {
        "benchmark": "JOB-4 SQLite store test",
        "started_utc": datetime.now(timezone.utc).isoformat(),
        "build_profile": "Cargo test",
        "build_environment": BUILD_ENV.copy(),
        "test_arguments": TEST_ARGS,
        "warmups_per_revision": WARMUPS_PER_REVISION,
        "runs_per_revision": RUNS_PER_REVISION,
        "p95_definition": "nearest rank per run, median of measured runs per revision",
        "io_definition": "Linux child block I/O counters in bytes",
        "revisions": {role: {"commit": getattr(args, role)} for role in ("baseline", "candidate")},
        "runs": [],
    }
    try:
        with tempfile.TemporaryDirectory(prefix="fleetworks-job4-", dir=args.scratch_dir) as directory:
            scratch = Path(directory).resolve()
            report["host"] = host_details(scratch, args.storage)
            status = 0 if benchmark(args, scratch, report) else 1
    except (OSError, ValueError, subprocess.SubprocessError, tarfile.TarError) as error:
        report["error"] = str(error)
        status = 2
    report["finished_utc"] = datetime.now(timezone.utc).isoformat()
    print(json.dumps(report, indent=2))
    return status


if __name__ == "__main__":
    sys.exit(main())
