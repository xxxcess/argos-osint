#!/usr/bin/env python3
"""Run the canonical Linux native verification job on Depot and collect its evidence."""
import argparse
from collections import deque
from datetime import datetime
import json
import math
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
import sys
from tempfile import TemporaryDirectory
import time
from urllib.error import HTTPError, URLError
from urllib.parse import urlsplit
from urllib.request import Request, urlopen
from zipfile import BadZipFile, ZipFile

WORKFLOW = Path(".github/workflows/fleetworks-native-linux.yml")
API = "https://api.depot.dev/depot.ci.v1.CIService"
RUNNER = "depot-ubuntu-24.04-8"
ARTIFACTS = {
    "app": "Fleetworks-Linux-Desktop-App-",
    "ui": "Fleetworks-Linux-Desktop-UI-Captures-",
    "verification": "Fleetworks-Linux-Desktop-Verification-",
}
TIMED_PHASES = (
    ("linux-native-unit-tests", "Rust unit tests"),
    ("linux-native-ui-fixtures", "UI fixtures"),
    ("linux-native-startup-motion", "Startup motion"),
    ("linux-native-package-verification", "Package and smoke"),
    ("linux-native-http-ipc-parity", "HTTP/IPC parity"),
)
FAILED = {"failed", "cancelled"}
LOG_TAIL_LINES = 400
LOG_SIGNAL_LINES = 100
LOG_LINE_CHARS = 2000
LOG_PAGES = 12
LOG_PAGE_BYTES = 512 * 1024
LOG_EXCERPT_BYTES = 64 * 1024
LOG_READ_SECONDS = 15
LOG_SIGNAL = re.compile(r"^test .+ FAILED$|panicked at|^test result:|^error(\[|:)|^failures:$")
ANSI = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]")


def render_workflow(source, sha, pair, phase, *, pack_run_id, pack_run_attempt, release_version=""):
    # Keep the canonical job, workspace, and environment. GitHub-only triggers,
    # inputs, and concurrency groups are resolved by the caller.
    env = re.search(r"(?ms)^env:\n((?:^[ \t]+[^\n]*\n)+)", source)
    _, separator, jobs = source.partition("\njobs:\n")
    native_job, pack_job, _ = jobs.partition("\n  inbox_qa_pack:\n")
    runner_line = "    runs-on: ubuntu-24.04\n"
    if not env or not separator or not pack_job or native_job.count(runner_line) != 1:
        raise ValueError("Linux native workflow structure changed")
    # The enclosing GitHub workflow already prepared the pack. Run only the
    # canonical packaging job and fetch that artifact from its source run.
    native_job, removed = re.subn(r"(?m)^    needs: inbox_qa_pack\n    if: [^\n]+\n", "", native_job)
    if removed != 1:
        raise ValueError("Linux native pack dependency changed")
    inputs = {
        "expected-head": sha,
        "mode": "nightly",
        "profile": "release" if release_version else "debug",
        "release-version": release_version,
        "pack-run-id": pack_run_id,
        "pack-run-attempt": str(pack_run_attempt),
        "capture-ui": True,
        "pilot-cache-key": pair,
        "pilot-cache-phase": phase,
    }

    def resolve(match):
        key = match[1]
        if key not in inputs:
            raise ValueError(f"Missing Depot pilot value for Linux native input {key}")
        # Valid in both implicit if expressions and ${{ }} expressions.
        return f"fromJSON('{json.dumps(inputs[key])}')"

    body = re.sub(r"\binputs\.([a-z0-9-]+)\b", resolve, "env:\n" + env[1] + "\njobs:\n" + native_job)
    body = body.replace(runner_line, f"    runs-on: {RUNNER}\n")
    purpose = f"pilot ({phase})" if phase else f"release ({release_version})"
    return (
        f"name: Fleetworks Linux native {purpose}\n"
        "on: workflow_dispatch\n"
        "permissions:\n  contents: read\n  actions: read\n\n" + body
    )


def depot_request(method, token, *, max_response_bytes=None, **fields):
    request = Request(
        f"{API}/{method}",
        data=json.dumps(fields).encode(),
        headers={
            "Authorization": f"Bearer {token}",
            "Content-Type": "application/json",
            "Connect-Protocol-Version": "1",
        },
    )
    # Polling calls are safe to retry. Replaying Run can start a duplicate job.
    attempts = 1 if method == "Run" else 3
    for attempt in range(attempts):
        try:
            with urlopen(request, timeout=30) as response:
                if max_response_bytes is None:
                    return json.load(response)
                if response.geturl() != request.full_url:
                    raise RuntimeError("Depot redirected the bounded diagnostic request")
                body = response.read(max_response_bytes + 1)
                if len(body) > max_response_bytes:
                    raise RuntimeError("Depot diagnostic response exceeds its byte limit")
                return json.loads(body)
        except HTTPError as error:
            status = error.code
            if status not in {429, 500, 502, 503, 504} or attempt == attempts - 1:
                raise RuntimeError(f"Depot {method} returned HTTP {status}") from None
        except (URLError, TimeoutError):
            if attempt == attempts - 1:
                raise RuntimeError(f"Depot {method} failed to connect") from None
        time.sleep(5)


def clean_log_line(body, token):
    """Return one printable log line with ANSI codes, control bytes and credentials removed."""
    line = ANSI.sub("", body).replace("\r", "")
    line = "".join(char for char in line if char == "\t" or char.isprintable())
    if token:
        line = line.replace(token, "***")
    line = re.sub(r"(?i)(\bauthorization:[ \t]*).*", r"\1***", line)
    line = re.sub(r"(?i)(\bauthorization[ \t]+)(bearer[ \t]+)?\S+", r"\1***", line)
    return re.sub(r"(?i)bearer\s+\S+", "bearer ***", line)[:LOG_LINE_CHARS]


def failure_excerpt(lines, tail=LOG_TAIL_LINES, signals=LOG_SIGNAL_LINES):
    """Pick the test-failure lines and the last lines of a job log, bounded in size."""
    end = deque(lines, maxlen=tail)
    found = [line for line in lines if LOG_SIGNAL.search(line)][:signals]
    return found, list(end)


def attempt_logs(token, attempt_id):
    """Collect a bounded window of cleaned log lines for one verified attempt."""
    lines, page = [], ""
    for _ in range(LOG_PAGES):
        response = depot_request("GetJobAttemptLogs", token, max_response_bytes=LOG_PAGE_BYTES,
                                 attemptId=attempt_id, pageToken=page)
        lines.extend(clean_log_line(item.get("body", ""), token) for item in response.get("lines", []))
        page = response.get("nextPageToken", "")
        if not page:
            return lines, False
    return lines, True


def log_read_timeout(_signum, _frame):
    # A socket timeout bounds individual operations, including retries.
    # The broker's process-wide alarm bounds the entire diagnostic read.
    raise RuntimeError("Depot diagnostic read timed out")


def report_attempt_failure(token, attempt_id, job_key, directory, summary_path=None):
    """Publish a bounded excerpt for the broker's verified failed attempt."""
    try:
        previous = signal.signal(signal.SIGALRM, log_read_timeout)
        try:
            signal.setitimer(signal.ITIMER_REAL, LOG_READ_SECONDS)
            lines, page_limit_reached = attempt_logs(token, attempt_id)
        finally:
            signal.setitimer(signal.ITIMER_REAL, 0)
            signal.signal(signal.SIGALRM, previous)
    except (RuntimeError, OSError, AttributeError, KeyError, TypeError, ValueError) as error:
        status = re.fullmatch(r"Depot GetJobAttemptLogs returned HTTP ([1-5][0-9]{2})", str(error))
        reason = f"Depot returned HTTP {status[1]}" if status else "diagnostic read failed or exceeded its bounds"
        print(f"::warning::Unable to fetch Depot failure logs: {reason}", flush=True)
        return False

    found, end = failure_excerpt(lines)
    heading = f"Depot job {job_key} (attempt 1): {len(lines)} log lines read"
    sections = [heading]
    if found:
        sections += ["", "Test failure lines:", *found]
    sections += ["", f"Last {len(end)} collected lines:", *end]
    if page_limit_reached:
        sections += ["", "Log collection stopped at its page limit."]
    excerpt = "\n".join(sections) + "\n"
    data = excerpt.encode("utf-8")
    if len(data) > LOG_EXCERPT_BYTES:
        notice = b"\nLog excerpt shortened to its size limit.\n"
        excerpt = data[:LOG_EXCERPT_BYTES - len(notice)].decode("utf-8", "ignore") + notice.decode("ascii")

    # Log text is untrusted: stop workflow commands while printing it.
    stop = secrets.token_hex(16)
    print(f"::group::Depot failure log\n::stop-commands::{stop}\n{excerpt}::{stop}::\n::endgroup::", flush=True)
    (Path(directory) / "depot-failure.log").write_text(excerpt, encoding="utf-8")
    if summary_path:
        fence = "`" * (max((len(run) for run in re.findall("`+", excerpt)), default=0) + 3)
        with Path(summary_path).open("a", encoding="utf-8") as summary:
            print(f"### Depot failure log\n\n{fence}text\n{excerpt}{fence}", file=summary)
    return True


def wait_for_run(token, run_id):
    deadline = time.monotonic() + 67 * 60
    previous = None
    while time.monotonic() < deadline:
        run = depot_request("GetRun", token, runId=run_id)
        status = run["status"]
        if status != previous:
            print(f"Depot run {run_id}: {status}", flush=True)
            previous = status
        if status in FAILED or status == "finished":
            return run
        time.sleep(15)
    raise RuntimeError(f"Timed out waiting for Depot run {run_id}")


def elapsed(started, finished):
    start = datetime.fromisoformat(started.replace("Z", "+00:00"))
    end = datetime.fromisoformat(finished.replace("Z", "+00:00"))
    seconds = (end - start).total_seconds()
    if seconds < 0:
        raise ValueError("Depot returned timestamps out of order")
    return seconds


def download_artifact(token, artifact, destination):
    url = depot_request("GetArtifactDownloadURL", token, artifactId=artifact["artifactId"])["url"]
    if urlsplit(url).scheme != "https":
        raise RuntimeError("Depot artifact URL must use HTTPS")
    try:
        # Use a separate request so the signed storage URL never sees the CI token.
        with urlopen(url, timeout=120) as response, destination.open("wb") as file:
            shutil.copyfileobj(response, file)
    except (URLError, TimeoutError):
        raise RuntimeError(f"Unable to download artifact {artifact['name']}") from None
    if destination.stat().st_size != int(artifact["sizeBytes"]):
        raise ValueError(f"Incomplete Depot artifact {artifact['name']}")


def fetch_artifacts(token, run_id, job, directory, sha, profile, phase=""):
    response = depot_request("ListArtifacts", token, runId=run_id, jobId=job["jobId"])
    artifacts = {}
    for kind, prefix in ARTIFACTS.items():
        matches = [
            item for item in response["artifacts"]
            if item["name"].startswith(f"{prefix}x86_64-{profile}-{sha}-")
            and (not phase or item["name"].endswith(f"-{phase}"))
        ]
        if len(matches) != 1:
            raise ValueError(f"Expected exactly one {kind} artifact from Depot run {run_id}")
        artifact = matches[0]
        destination = directory / f"{kind}.zip"
        download_artifact(token, artifact, destination)
        artifacts[kind] = destination
    return artifacts


def pilot_timings(archive, sha, phase):
    with ZipFile(archive) as evidence:
        cache_state = evidence.read("pilot-cache-state.txt").decode().strip()
        expected = f"{phase}: Cargo cache {'miss' if phase == 'cold' else 'hit'}"
        if cache_state != expected:
            raise ValueError(f"Depot {phase} run did not verify the expected Cargo cache state")
        timings = {}
        for line in evidence.read("fleetworks-timings.jsonl").splitlines():
            record = json.loads(line)
            if record["revision"] != sha or record["exit"] != 0:
                raise ValueError(f"Invalid timing record for Depot {phase} run")
            name, seconds = record["phase"], record["seconds"]
            if name in timings or not isinstance(seconds, (int, float)) or not math.isfinite(seconds) or seconds < 0:
                raise ValueError(f"Invalid timing for {phase} {name}")
            timings[name] = seconds
        if timings.keys() != {name for name, _ in TIMED_PHASES}:
            raise ValueError(f"Incomplete timing evidence for Depot {phase} run")
    return cache_state, timings


def run_native_job(args, token, workflow):
    created = depot_request(
        "Run", token, repo=args.repo, sha=args.sha, ref=args.ref, workflowContent=[workflow],
    )
    run_id = created["runId"]
    url = f"https://depot.dev/orgs/{created['orgId']}/workflows/{run_id}"
    print(f"Depot Linux native run: {url}", flush=True)
    try:
        run = wait_for_run(token, run_id)
    except (KeyboardInterrupt, RuntimeError):
        try:
            depot_request("CancelRun", token, runId=run_id)
        except RuntimeError as error:
            print(error, file=sys.stderr)
        raise
    if run["sha"] != args.sha or run["repo"].lower() != args.repo.lower():
        raise RuntimeError(f"Depot run identity did not match {args.repo}@{args.sha}")
    status = depot_request("GetRunStatus", token, runId=run_id)
    jobs = [job for workflow in status["workflows"] for job in workflow["jobs"]]
    if run["status"] != "finished" or len(jobs) != 1:
        raise RuntimeError(f"Depot verification failed or produced unexpected jobs: {url}")
    job = depot_request("GetJob", token, jobId=jobs[0]["jobId"])
    if job["jobConclusion"] != "success" or job["currentAttempt"] != 1:
        raise RuntimeError(f"Depot verification did not pass on the first attempt: {url}")
    return run, job, url


def benchmark(args, token, source, phase):
    workflow = render_workflow(source, args.sha, args.pair, phase,
                               pack_run_id=args.pack_run_id, pack_run_attempt=args.pack_run_attempt)
    run, job, url = run_native_job(args, token, workflow)
    run_id = run["runId"]
    directory = args.output / phase
    directory.mkdir(parents=True, exist_ok=False)
    artifacts = fetch_artifacts(token, run_id, job, directory, args.sha, "debug", phase)
    cache_state, timings = pilot_timings(artifacts["verification"], args.sha, phase)
    return {
        "run_id": run_id,
        "url": url,
        "cache_state": cache_state,
        "queue_seconds": elapsed(run["createdAt"], job["jobStartedAt"]),
        "job_seconds": elapsed(job["jobStartedAt"], job["jobFinishedAt"]),
        "timings_seconds": timings,
    }


def markdown(comparison):
    cold, warm = (comparison["phases"][phase] for phase in ("cold", "warm"))
    lines = [
        f"### Depot Linux native pilot at `{comparison['sha']}`",
        "",
        "| Duration | Depot cold (Cargo cache miss) | Depot warm (Cargo cache hit) |",
        "| --- | ---: | ---: |",
        f"| Queue and startup | {cold['queue_seconds']:.1f} s | {warm['queue_seconds']:.1f} s |",
        f"| Job wall time | {cold['job_seconds']:.1f} s | {warm['job_seconds']:.1f} s |",
    ]
    for key, label in TIMED_PHASES:
        lines.append(f"| {label} | {cold['timings_seconds'][key]:.1f} s | {warm['timings_seconds'][key]:.1f} s |")
    if cold["job_seconds"] > 0:
        change = (warm["job_seconds"] / cold["job_seconds"] - 1) * 100
        lines.extend(["", f"Warm job wall time changed by {change:+.1f}% from cold."])
    lines.extend(["", f"[Depot cold run]({cold['url']}) · [Depot warm run]({warm['url']})", ""])
    return "\n".join(lines)


def nightly_release(args, token, source):
    if args.ref != "refs/heads/nightly":
        raise ValueError("Depot release dispatch requires the nightly branch")
    workflow = render_workflow(source, args.sha, "", "", release_version=args.release_version,
                               pack_run_id=args.pack_run_id, pack_run_attempt=args.pack_run_attempt)
    run, job, url = run_native_job(args, token, workflow)
    args.output.mkdir(parents=True, exist_ok=False)
    with TemporaryDirectory(dir=args.output) as temporary:
        artifacts = fetch_artifacts(token, run["runId"], job, Path(temporary), args.sha, "release")
        for kind, archive in artifacts.items():
            with ZipFile(archive) as package:
                package.extractall(args.output / kind)
    return (
        f"### Linux native release built on Depot at `{args.sha}`\n\n"
        f"[Verified release build]({url}) · "
        f"{elapsed(job['jobStartedAt'], job['jobFinishedAt']):.1f} s job wall time\n"
    )


def run_pilot(args, token, source):
    phases = {}
    for phase in ("cold", "warm"):
        result = benchmark(args, token, source, phase)
        (args.output / phase / "result.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
        phases[phase] = result
    comparison = {"repository": args.repo, "sha": args.sha, "runner": RUNNER, "phases": phases}
    (args.output / "comparison.json").write_text(json.dumps(comparison, indent=2) + "\n", encoding="utf-8")
    return markdown(comparison)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", required=True)
    parser.add_argument("--sha", required=True)
    parser.add_argument("--ref", required=True)
    parser.add_argument("--pack-run-id", required=True)
    parser.add_argument("--pack-run-attempt", type=int, required=True)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--pair")
    mode.add_argument("--release-version")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if not re.fullmatch(r"[0-9a-f]{40}", args.sha):
        parser.error("--sha must be a full lower-case Git SHA")
    if not re.fullmatch(r"[1-9][0-9]*", args.pack_run_id) or args.pack_run_attempt < 1:
        parser.error("The Assistant pack requires an exact GitHub Actions source run and attempt")
    expected_pair = r"linux-native-pilot-v1-[0-9]+-[0-9]+-" + args.sha
    if args.pair is not None and not re.fullmatch(expected_pair, args.pair):
        parser.error("--pair must identify the GitHub run, attempt and exact SHA")
    if args.release_version is not None and not re.fullmatch(r"[0-9][A-Za-z0-9.+-]*", args.release_version):
        parser.error("--release-version must be a version starting with a digit")

    token = os.environ.get("DEPOT_CI_TOKEN")
    if not token:
        parser.error("Configure the DEPOT_LINUX_NATIVE_PILOT_TOKEN Actions secret with a Depot CI token")
    source = WORKFLOW.read_text(encoding="utf-8")
    report = run_pilot(args, token, source) if args.pair else nightly_release(args, token, source)
    print(report)
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        with Path(summary).open("a", encoding="utf-8") as file:
            file.write(report)


def interrupt(_signum, _frame):
    raise KeyboardInterrupt


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, interrupt)
    try:
        main()
    except (BadZipFile, KeyError, OSError, RuntimeError, ValueError) as error:
        sys.exit(str(error))
    except KeyboardInterrupt:
        sys.exit("Depot Linux native pilot cancelled")
