"""Reconcile native review labels using GitHub Actions artifact and job records."""

from argparse import ArgumentParser
from dataclasses import dataclass
from datetime import datetime, timedelta, timezone
import json
import os
import re
import subprocess
from urllib.parse import quote


WORKFLOW = "repos/{repository}/actions/workflows/fleetworks.yml/runs"
PREVIEW_TITLE = "Fleetworks early Mac preview #{number}"
PREVIEW_PIN = "Pin nightly PR #{number} at {head} for early Mac review"
LINUX_UPLOADS = {
    "Upload Linux native candidate archive": "Build, verify and package Linux native (debug)",
    "Relocate the exact native candidate for Actions package consumers": "Run and verify on Depot CI",
}
MAC_UPLOAD = "Retain the verified debug app for pull-request review"
PLATFORMS = {
    "linux": ("Fleetworks-Linux-Desktop-App-x86_64-debug", ""),
    "macos(Apple)": ("Fleetworks-macOS-Desktop-App-debug", "aarch64-apple-darwin"),
    "macos(Intel)": ("Fleetworks-macOS-Desktop-App-debug", "x86_64-apple-darwin"),
}


@dataclass(frozen=True)
class Review:
    number: int
    id: int
    repository_id: int
    source_repository_id: int
    branch: str
    head: str


def api(path, *, method="GET", fields=(), paginate=False):
    args = ["gh", "api", "--method", method, path]
    if paginate:
        args.extend(["--paginate", "--slurp", "-f", "per_page=100"])
    for key, value in fields:
        args.extend(["-f", f"{key}={value}"])
    result = subprocess.check_output(args, text=True, timeout=60)
    return json.loads(result) if result else None


def records(path, key, **fields):
    return (
        record for page in api(path, fields=fields.items(), paginate=True)
        for record in page[key]
    )


def pull(repository, number):
    pr = api(f"repos/{repository}/pulls/{number}")
    head, base = pr["head"], pr["base"]
    if pr["state"] != "open" or base["ref"] != "nightly" or head["repo"] is None:
        return None, set()
    review = Review(
        pr["number"], pr["id"], base["repo"]["id"], head["repo"]["id"], head["ref"], head["sha"],
    )
    return review, {label["name"] for label in pr["labels"]} & PLATFORMS.keys()


def review_runs(repository, review, now):
    path = WORKFLOW.format(repository=repository)
    for event in ("pull_request", "workflow_dispatch"):
        yield from records(path, "workflow_runs", event=event, head_sha=review.head)
    if review.repository_id == review.source_repository_id:
        # The 30-day rerun window can be followed by 14 days of artifact retention.
        cutoff = (now - timedelta(days=45)).date()
        for run in records(path, "workflow_runs", event="workflow_dispatch", created=f">={cutoff}"):
            if run["display_title"] == PREVIEW_TITLE.format(number=review.number):
                yield run


def current_run_source(run, review):
    return (
        run["head_sha"] == review.head
        and run["head_branch"] == review.branch
        and run["head_repository"]["id"] == review.source_repository_id
    )


def associated_pull(run, review):
    # The nested head SHA and base SHA can change after GitHub creates a run.
    return any(
        pr["id"] == review.id and pr["number"] == review.number
        and pr["base"]["ref"] == "nightly" and pr["base"]["repo"]["id"] == review.repository_id
        and pr["head"]["ref"] == review.branch and pr["head"]["repo"]["id"] == review.source_repository_id
        for pr in run["pull_requests"]
    )


def platform_artifact(artifact, run, review, now):
    submitted = artifact.get("workflow_run") or {}
    if (
        artifact["expired"]
        or artifact["size_in_bytes"] <= 0
        or not re.fullmatch(r"sha256:[0-9a-f]{64}", artifact.get("digest") or "")
        or datetime.fromisoformat(artifact["expires_at"].replace("Z", "+00:00")) <= now
        or submitted.get("id") != run["id"]
        or submitted.get("head_sha") != run["head_sha"]
        or submitted.get("head_branch") != run["head_branch"]
        or submitted.get("head_repository_id") != run["head_repository"]["id"]
        or submitted.get("repository_id") != review.repository_id
    ):
        return None
    for label, (prefix, target) in PLATFORMS.items():
        platform = f"{prefix}-{target}" if target else prefix
        name = f"{platform}-{review.head}-{run['id']}."
        match = re.fullmatch(re.escape(name) + r"([1-9][0-9]*)", artifact["name"])
        if match and (attempt := int(match[1])) <= run["run_attempt"]:
            return label, attempt
    return None


def succeeded_step(job, name):
    return any(
        step["name"] == name and step["conclusion"] == "success"
        for step in job["steps"]
    )


def upload_succeeded(jobs, label):
    successful = [job for job in jobs if job["conclusion"] == "success"]
    _, target = PLATFORMS[label]
    if target:
        return any(
            job["name"].endswith(f" / {target} / Native app and real-view fixtures")
            and succeeded_step(job, MAC_UPLOAD)
            for job in successful
        )
    return any(
        job["name"].endswith(f" / {suffix}") and succeeded_step(job, step)
        for job in successful
        for step, suffix in LINUX_UPLOADS.items()
    )


def review_artifacts(repository, review, now):
    available = {}
    seen = set()
    for run in review_runs(repository, review, now):
        run_id = run["id"]
        if run_id in seen:
            continue
        seen.add(run_id)
        if run["repository"]["id"] != review.repository_id or not run["head_repository"]:
            continue
        is_source = current_run_source(run, review)
        if run["event"] == "pull_request":
            if not is_source or not associated_pull(run, review):
                continue
        elif run["event"] == "workflow_dispatch":
            if (
                review.source_repository_id != review.repository_id
                or run["head_repository"]["id"] != review.repository_id
            ):
                continue
            if not is_source and run["display_title"] != PREVIEW_TITLE.format(number=review.number):
                continue
        else:
            continue

        path = f"repos/{repository}/actions/runs/{run_id}"
        candidates = []
        for artifact in records(f"{path}/artifacts", "artifacts"):
            match = platform_artifact(artifact, run, review, now)
            if match and (is_source or match[0] != "linux"):
                candidates.append((artifact, *match))
        if not candidates:
            continue
        jobs_by_attempt = {}
        for job in records(f"{path}/jobs", "jobs", filter="all"):
            jobs_by_attempt.setdefault(job["run_attempt"], []).append(job)
        for artifact, label, attempt in candidates:
            jobs = jobs_by_attempt.get(attempt, ())
            if not is_source and not any(
                job["name"] == "Verify the early Mac source"
                and succeeded_step(job, PREVIEW_PIN.format(number=review.number, head=review.head))
                for prior_attempt, prior_jobs in jobs_by_attempt.items()
                if prior_attempt <= attempt
                for job in prior_jobs
            ):
                continue
            if upload_succeeded(jobs, label) and (
                label not in available or artifact["id"] > available[label]["id"]
            ):
                available[label] = artifact
    return available


def remove_label(repository, number, label):
    try:
        api(f"repos/{repository}/issues/{number}/labels/{quote(label, safe='')}", method="DELETE")
    except subprocess.CalledProcessError:
        _, labels = pull(repository, number)
        if label in labels:
            raise


def synchronize(repository, number, head, dry_run):
    review, _ = pull(repository, number)
    if review is None or (head and review.head != head):
        print(f"PR #{number} no longer matches the requested nightly review.")
        return None, {}

    for _ in range(4):
        available = review_artifacts(repository, review, datetime.now(timezone.utc))
        current, labels = pull(repository, number)
        if current is None:
            return None, {}
        if current != review:
            review = current
            continue
        if dry_run:
            return review, available

        add = available.keys() - labels
        remove = labels - available.keys()
        if add:
            api(
                f"repos/{repository}/issues/{number}/labels", method="POST",
                fields=[("labels[]", label) for label in sorted(add)],
            )
        for label in sorted(remove):
            remove_label(repository, number, label)
        if not add and not remove:
            return review, available
        current, _ = pull(repository, number)
        if current is None:
            return None, {}
        if current == review and not remove:
            return review, available
        # Recheck after removal to catch an upload that raced the label change.
        review = current
    raise SystemExit(f"PR #{number} changed repeatedly during review label synchronization.")


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--repository", default=os.environ.get("GITHUB_REPOSITORY"))
    parser.add_argument("--pr", type=int, required=True)
    parser.add_argument("--head", default="")
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args()
    if not args.repository or not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", args.repository):
        parser.error("Provide the GitHub owner and repository.")
    if args.pr < 1 or (args.head and not re.fullmatch(r"[0-9a-f]{40}", args.head)):
        parser.error("Provide a positive PR number and, when specified, a full source SHA.")

    review, available = synchronize(args.repository, args.pr, args.head, args.dry_run)
    if review is None:
        return
    host = os.environ.get("GITHUB_SERVER_URL", "https://github.com")
    lines = [f"Native review packages for PR #{review.number} at `{review.head}`"]
    for label, artifact in sorted(available.items()):
        run_id = artifact["workflow_run"]["id"]
        url = f"{host}/{args.repository}/actions/runs/{run_id}/artifacts/{artifact['id']}"
        lines.append(f"- [{label}]({url})")
    if not available:
        lines.append("No current native review packages are available.")
    output = "\n".join(lines) + "\n"
    print(output, end="")
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(summary, "a", encoding="utf-8") as handle:
            handle.write(output)


if __name__ == "__main__":
    main()
