#!/usr/bin/env python3
"""Select Fleetworks PR lanes without changing the source-bound release plan."""

import argparse
import json
import os
import re
import subprocess
import time
from pathlib import Path


# These files are verified by the scope job itself. Exercise changed orchestration
# with a native candidate, and route changes to reusable backend checks by owner.
POLICY_SCOPES = {
    ".github/workflows/fleetworks.yml": {"desktop", "local_backend"},
    ".github/workflows/embedded.yml": {"server", "storage", "local_backend"},
    ".github/workflows/gsd-nightly-core.yml": {"server", "storage", "queue", "bert", "local_backend"},
    ".github/workflows/gsd-nightly-ui.yml": {"desktop", "local_backend", "web"},
    ".github/workflows/fleetworks-native-linux-route.yml": {"desktop", "local_backend"},
    ".github/workflows/fleetworks-native-linux-depot-pilot.yml": {"desktop", "local_backend"},
    ".github/workflows/fleetworks-depot-review.yml": {"desktop", "local_backend", "server", "storage", "queue", "bert", "web"},
    ".github/scripts/fleetworks_ci.py": {"desktop", "local_backend"},
    ".github/scripts/test_fleetworks_ci.py": {"desktop", "local_backend"},
    "scripts/depot_native_ci.py": {"desktop", "local_backend"},
    "scripts/depot_review_ci.py": {"desktop", "local_backend", "server", "storage", "queue", "bert", "web"},
    ".github/scripts/test_depot_review_ci.py": {"desktop", "local_backend", "server", "storage", "queue", "bert", "web"},
    "scripts/fleetworks_verify.py": {"desktop", "local_backend"},
    "scripts/test_fleetworks_verify.py": {"desktop", "local_backend"},
    "deploy/compose.yml": {"server", "compose", "web", "web_dev"},
    "crates/argos-osint-api/tests/classifier_activation.rs": {"desktop", "server", "storage"},
}
ARCHITECTURES = {
    "amd64": ("ubuntu-24.04", "x86_64", "ELF 64-bit.*x86-64"),
    "arm64": ("ubuntu-24.04-arm", "aarch64", "ELF 64-bit.*(aarch64|ARM aarch64)"),
}
MACOS_RUNNERS = {
    "x86_64-apple-darwin": "macos-15-intel",
    "aarch64-apple-darwin": "macos-15",
}
MACOS_REUSE_SECONDS = 225 * 60
MACOS_POLL_SECONDS = 30
SCOPES = {
    "bert", "compose", "desktop", "images", "local_backend",
    "queue", "server", "storage", "web", "web_dev",
}
BACKEND_IMAGES = {"runtime", "search-index", "surrealdb"}

INBOX_QA_PATHS = {
    ".github/scripts/inbox_qa_artifact.py",
    ".github/scripts/inbox_qa_smoke_receipt.py",
    ".github/workflows/fleetworks-inbox-qa-pack.yml",
    ".github/workflows/fleetworks-inbox-qa-smoke.yml",
    "apps/fleetworks-desktop/examples/native_fixture.rs",
    "apps/fleetworks-desktop/src/chat_ui.rs",
    "apps/fleetworks-desktop/src/inbox.rs",
    "apps/fleetworks-desktop/src/workstation_settings.rs",
    "Cargo.lock",
    "Cargo.toml",
    "crates/argos-osint-api/src/inbox_qa.rs",
    "crates/argos-osint-core/src/nlp/conversation.rs",
    "crates/argos-osint-core/src/storage/inbox_qa.rs",
    "crates/fleetworks-contracts/src/chat.rs",
    "crates/fleetworks-contracts/src/ipc.rs",
    "crates/fleetworks-contracts/src/qa_calculation.rs",
    "crates/fleetworks-contracts/src/qa_worker.rs",
    "crates/fleetworks-jobs/src/workstation_context.rs",
    "rust-toolchain.toml",
    "scripts/agent_cargo.py",
    "scripts/fleetworks_workstation_bench.py",
    "scripts/test_fleetworks_workstation_bench.py",
    "services/api-host/src/local_ipc.rs",
    "services/api-host/tests/http_ipc_parity.rs",
}
INBOX_QA_PREFIXES = (
    "apps/fleetworks-desktop/src/inbox_qa",
    "crates/argos-osint-api/src/inbox_qa/",
    "crates/argos-osint-core/src/storage/inbox_qa/",
    "crates/fleetworks-contracts/src/chat/qa",
    "crates/fleetworks-contracts/src/client/inbox_qa",
    "scripts/fleetworks_qa_",
    "scripts/test_fleetworks_qa_",
    "services/api-host/src/inbox_qa",
    "services/api-host/src/qa_",
    "tools/assistant-bert/",
)


def inbox_qa_path(path):
    return not path.endswith(".md") and (path in INBOX_QA_PATHS or path.startswith(INBOX_QA_PREFIXES))


def inbox_qa_affected(scope):
    if scope.get("components", "auto") != "auto" and not {"desktop", "local_backend"}.intersection(scope["scopes"]):
        return False
    if not Path("tools/assistant-bert/Cargo.toml").is_file():
        return False
    if scope["full"]:
        return scope.get("components") in ("auto", "all")
    if not all(exact_revision(scope.get(key)) for key in ("base", "head")):
        return True
    separator = ".." if scope["event"] == "push" else "..."
    try:
        paths = subprocess.check_output(
            ["git", "diff", "--name-only", "--no-renames", "-z",
             f"{scope['base']}{separator}{scope['head']}", "--"],
            stderr=subprocess.DEVNULL,
        )
    except (OSError, subprocess.CalledProcessError):
        return True
    return any(inbox_qa_path(os.fsdecode(path)) for path in paths.split(b"\0"))


def path_selection(planner, path):
    if not path or path.startswith("docs/design/"):
        return set(), set()
    if path in POLICY_SCOPES:
        return POLICY_SCOPES[path], set()
    # The standalone model, pack, and QA workflow have their own lane.
    if path.startswith(("tools/assistant-bert/", "scripts/fleetworks_qa_", "scripts/test_fleetworks_qa_")):
        return set(), set()
    if path in {
        ".github/workflows/fleetworks-inbox-qa-pack.yml",
        ".github/workflows/fleetworks-inbox-qa-smoke.yml",
        ".github/scripts/inbox_qa_artifact.py",
        ".github/scripts/inbox_qa_smoke_receipt.py",
        "scripts/fleetworks_workstation_bench.py",
        "scripts/test_fleetworks_workstation_bench.py",
    }:
        return set(), set()
    # Older trusted nightly planners do not yet classify the broker crate.
    if path.startswith("crates/fleetworks-broker/") and not path.endswith(".md"):
        return {"server", "queue", "images"}, {"runtime"}
    if path.startswith("assets/brand/"):
        scopes = {"desktop", "local_backend"}
        if not path.startswith(("assets/brand/orbit/", "assets/brand/reference/")):
            scopes.add("web")
        return scopes, set()
    return planner.path_scopes(path), planner.images_for(path)


def compare(planner, base, head):
    """Use classifiers from the trusted base for the actual three-dot PR diff."""
    scopes, images = set(), set()
    try:
        paths = planner.git_paths("diff", "--name-only", "--no-renames", "-z",
                                  f"{base}...{head}", "--")
        for path in paths:
            changed_scopes, changed_images = path_selection(planner, path)
            scopes.update(changed_scopes)
            images.update(changed_images)
    except (OSError, subprocess.CalledProcessError):
        scopes, images = set(planner.ALL_SCOPES), set(planner.ALL_IMAGES)
    return {
        "base": base,
        "components": "auto",
        "event": "pull_request",
        "format": 1,
        "full": False,
        "head": head,
        "image_arches": list(ARCHITECTURES),
        "image_targets": sorted(images),
        "scopes": sorted(scopes),
    }


def backend_matrix(arches):
    entries = []
    for arch in arches:
        runner, machine, executable = ARCHITECTURES[arch]
        entries.append({
            "arch": arch,
            "runner": runner,
            "machine": machine,
            "target": f"{machine}-unknown-linux-gnu",
            "executable": executable,
            "name": f"Linux {arch.upper()}",
        })
    return entries


def image_matrix(stage, targets, compose):
    entries = []
    for arch, (runner, _, _) in ARCHITECTURES.items():
        selected = targets
        smoke_compose = compose
        if stage == "first":
            selected = targets - {"web"} if arch == "amd64" else set()
        elif stage == "second" and arch == "amd64":
            selected = targets & {"web"}
            smoke_compose = False
        if selected:
            entries.append({
                "arch": arch,
                "runner": runner,
                "targets": ",".join(sorted(selected)),
                "compose": smoke_compose,
            })
    return entries


def review_image_matrix(stage, images, scopes, *, publish, full):
    """Select builds for smoke without adding verification targets to publication."""
    if publish and images:
        return []
    if not images and "compose" in scopes:
        targets = BACKEND_IMAGES | ({"web"} if "web" in scopes else set())
        images = image_matrix(stage, targets, True)
        if stage == "second":
            # A standalone Compose check uses only this pass's backend runner.
            images = [entry for entry in images if entry["arch"] == "arm64"]

    entries = []
    for image in images:
        dev = full and not publish and "web_dev" in scopes and image["arch"] == "amd64"
        entry = {**image, "dev": dev}
        if dev:
            targets = set(image["targets"].split(",")) | {"web"}
            entry.update(targets=",".join(sorted(targets)), compose=True)
        entries.append(entry)
    return entries


def verification(stage, plan, *, inbox_qa=False, early_macos=False):
    """Apply the pass to checks while leaving release publication inputs intact."""
    scope = plan["scope"]
    scopes = set(scope["scopes"])
    targets = set(scope["image_targets"])
    if stage == "first":
        scopes.difference_update({"web", "web_dev"})
        targets.discard("web")
        # The Web build planner may mark Compose for browser/relay tooling alone.
        if not (scopes & {"server", "storage", "queue"} or targets):
            scopes.discard("compose")
    arches = {
        "first": ["amd64"],
        "second": ["arm64"],
        "standard": list(ARCHITECTURES),
    }[stage]
    images = image_matrix(stage, targets, "compose" in scopes)
    full = stage == "standard" and scope["full"]
    review_images = review_image_matrix(stage, images, scopes, publish=plan.get("publish", False), full=full)
    if not images:
        scopes.discard("images")
    inbox_qa_release = stage == "standard" and plan.get("inbox_qa", False)
    inbox_qa_smoke = inbox_qa or inbox_qa_release
    desktop = "desktop" in scopes or inbox_qa_smoke
    companion = "local_backend" in scopes or inbox_qa_smoke
    desktop_linux = (desktop or companion) and stage != "second"
    desktop_macos = desktop and (stage != "first" or early_macos)
    return {
        **{name: name in scopes for name in sorted(SCOPES)},
        "desktop_linux": desktop_linux,
        # The Linux package exercises HTTP/IPC parity. The Mac app gate covers
        # client changes, so a companion-only change needs the Linux package.
        "core_native_linux": desktop_linux and companion and not desktop,
        "desktop_macos": desktop_macos,
        "inbox_qa": inbox_qa_smoke and (desktop_linux or desktop_macos),
        "backend_matrix": backend_matrix(arches),
        "backend_arch": arches[0] if len(arches) == 1 else "both",
        "image_matrix": images,
        "image_targets": ",".join(sorted(targets)),
        "review_image_matrix": review_images,
        "review_images": bool(review_images),
        "full": full,
    }


def build_providers(repository_provider, requested_builder):
    """Resolve the automatic route and any explicit manual image override."""
    if repository_provider not in ("", "github", "depot"):
        raise ValueError("FLEETWORKS_CI_PROVIDER must be github, depot, or unset")
    if requested_builder not in ("", "auto", "buildx", "depot"):
        raise ValueError("Image builder must be auto, buildx, or depot")
    automatic = "depot" if repository_provider == "depot" else "buildx"
    return automatic, automatic if requested_builder in ("", "auto") else requested_builder


def review_providers(stage, nightly_review, fork, repository_provider, requested_builder,
                     first_provider="", second_provider="", first_builder="", second_builder=""):
    """Select review compute independently from the standard or release provider."""
    automatic, selected = build_providers(repository_provider, requested_builder)
    if fork:
        return automatic, selected, "github"
    if not nightly_review or stage == "standard":
        return automatic, selected, "depot" if repository_provider == "depot" else "github"
    provider, image_builder = {
        "first": (first_provider or "depot", first_builder),
        "second": (second_provider or "depot", second_builder),
    }[stage]
    prefix = f"FLEETWORKS_{stage.upper()}_PASS"
    if provider not in {"github", "depot"}:
        raise ValueError(f"{prefix}_PROVIDER must be github, depot, or unset")
    if image_builder not in {"", "buildx", "depot"}:
        raise ValueError(f"{prefix}_IMAGE_BUILDER must be buildx, depot, or unset")
    selected = (
        requested_builder if requested_builder not in ("", "auto")
        else image_builder or ("depot" if provider == "depot" else "buildx")
    )
    return automatic, selected, provider


def exact_revision(value):
    return isinstance(value, str) and bool(re.fullmatch(r"(?!0{40}$)[a-f0-9]{40}", value))


def github_json(*arguments, timeout=None):
    return json.loads(subprocess.check_output(["gh", "api", *arguments], text=True, timeout=timeout))


def review_base(repository, branch, number, head):
    pr = github_json(f"repos/{repository}/pulls/{number}")
    source, destination = pr["head"], pr["base"]
    if (
        pr["state"] != "open"
        or pr.get("draft") is not False
        or (source.get("repo") or {}).get("full_name") != repository
        or (destination.get("repo") or {}).get("full_name") != repository
        or source["sha"] != head
        or f"refs/heads/{source['ref']}" != branch
        or not exact_revision(destination["sha"])
    ):
        raise ValueError("Dispatch the open non-draft same-repository PR branch at its current exact head")
    if destination["ref"] not in {"dev", "nightly", "main"}:
        parents = github_json(
            "--method", "GET", f"repos/{repository}/pulls", "-f", "state=all",
            "-f", f"head={repository.split('/')[0]}:{destination['ref']}",
        )
        if not any(
            (parent["state"] == "open" or parent.get("merged_at"))
            and parent["head"]["sha"] == destination["sha"]
            and parent["head"]["ref"] == destination["ref"]
            and (parent["head"].get("repo") or {}).get("full_name") == repository
            for parent in parents
        ):
            raise ValueError("Stacked review requires the current head of an open or merged parent PR")
    return destination["sha"], destination["ref"]


def applicable_first_run(run, number, head, base):
    # The nested PR head may change after the run was created.
    return run["event"] == "pull_request" and run["head_sha"] == head and any(
        record["number"] == int(number) and record["base"]["sha"] == base
        for record in run["pull_requests"]
    )


def latest_first_run(repository, number, head, base):
    pages = github_json(
        "--paginate", "--slurp", "--method", "GET",
        f"repos/{repository}/actions/workflows/fleetworks.yml/runs",
        "-f", "event=pull_request", "-f", f"head_sha={head}", "-f", "per_page=100",
    )
    latest = next((
        run for page in pages for run in page["workflow_runs"]
        if applicable_first_run(run, number, head, base)
    ), None)
    if latest is None or type(latest["id"]) is not int or latest["id"] < 1:
        raise ValueError("No first-pass run matches this PR, head, and base")
    return latest


def first_run_jobs(repository, run_id):
    # Successful jobs retained by a selective rerun still count for this run.
    pages = github_json(
        "--paginate", "--slurp",
        f"repos/{repository}/actions/runs/{run_id}/jobs?filter=latest&per_page=100",
    )
    return [job for page in pages for job in page["jobs"]]


def completed_success(job):
    return job["status"] == "completed" and job["conclusion"] == "success"


def require_first_gate(jobs, base):
    gates = [job for job in jobs if job["name"] == "Fleetworks required"]
    if len(gates) != 1 or not completed_success(gates[0]):
        raise ValueError("The latest first pass must have one successful Fleetworks required job")
    proofs = [
        step for step in gates[0].get("steps", ())
        if step["name"] == f"Require first-pass checks at {base}"
    ]
    if len(proofs) != 1 or not completed_success(proofs[0]):
        raise ValueError("The latest first-pass gate does not certify the current PR base")


def promote(repository, branch, number, head, revision, standard_base, components):
    """Allow the second pass after the required gate succeeds at the exact head and base."""
    if (
        not re.fullmatch(r"[1-9][0-9]{0,8}", number)
        or not exact_revision(head)
        or head != revision
        or standard_base
        or components != "auto"
    ):
        raise ValueError("Second pass requires an open PR number and exact branch head; omit base and components")
    base, base_ref = review_base(repository, branch, number, head)
    latest = latest_first_run(repository, number, head, base)
    require_first_gate(first_run_jobs(repository, latest["id"]), base)
    return base, base_ref, latest["id"]


def macos_verified(jobs, run_id, qa_required):
    """Return whether the successful first pass produced all required Mac evidence."""
    required = {}
    early_prefixes = []
    for target in MACOS_RUNNERS:
        package = f"GSD Nightly: UI / Mac app / {target} / "
        qa = f"Inbox QA Embedded / {target} / "
        early_prefixes.extend((package, qa))
        required[f"{package}Native app and real-view fixtures"] = True
        if qa_required:
            required[f"{qa}Packaged Embedded inference offline"] = False

    evidence = {}
    early_prefixes = tuple(early_prefixes)
    for job in jobs:
        name = job["name"]
        if name.startswith(early_prefixes) and job["conclusion"] in {
            "failure", "cancelled", "timed_out", "action_required", "startup_failure", "stale",
        }:
            raise ValueError(f"Early Mac verification failed or was cancelled in first-pass run {run_id}")
        if name in required:
            if name in evidence:
                raise ValueError(f"First-pass run {run_id} has ambiguous Mac verification evidence")
            evidence[name] = job
    for name, needs_archive in required.items():
        job = evidence.get(name)
        if job is None or not completed_success(job):
            return False
        if needs_archive:
            uploads = [
                step for step in job.get("steps", ())
                if step["name"] == "Retain the verified debug app for pull-request review"
            ]
            if len(uploads) != 1 or not completed_success(uploads[0]):
                return False
    return True


def bound_first_run(repository, branch, number, head, base, run_id):
    if review_base(repository, branch, number, head)[0] != base:
        raise ValueError("The current PR base differs from the promoted base")
    latest = latest_first_run(repository, number, head, base)
    if latest["id"] != run_id:
        raise ValueError("The promoted first pass is no longer the latest run for this PR, head, and base")
    return latest


def reuse_macos(repository, branch, number, head, base, first_run_id, qa_required):
    """Wait for the bound first pass, then verify its Mac results for this revision."""
    if (
        not re.fullmatch(r"[1-9][0-9]{0,8}", number)
        or not exact_revision(head)
        or not exact_revision(base)
        or not re.fullmatch(r"[1-9][0-9]{0,19}", first_run_id)
    ):
        raise ValueError("Mac reuse requires the exact PR, head, base, and first-pass run ID")
    run_id = int(first_run_id)
    run = bound_first_run(repository, branch, number, head, base, run_id)
    deadline = time.monotonic() + MACOS_REUSE_SECONDS
    failed_reads = 0
    while run["status"] != "completed":
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise ValueError(f"Timed out waiting for first-pass run {run_id} to finish")
        time.sleep(min(MACOS_POLL_SECONDS, remaining))
        try:
            run = github_json(f"repos/{repository}/actions/runs/{run_id}", timeout=60)
        except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
            failed_reads += 1
            if failed_reads >= 3:
                raise
            continue
        failed_reads = 0
        if run["id"] != run_id or not applicable_first_run(run, number, head, base):
            raise ValueError(f"First-pass run {run_id} no longer matches the PR, head, and base")

    jobs = first_run_jobs(repository, run_id)
    current = bound_first_run(repository, branch, number, head, base, run_id)
    if (
        current["run_attempt"] != run["run_attempt"]
        or current["status"] != "completed"
        or current["conclusion"] != run["conclusion"]
    ):
        raise ValueError(f"First-pass run {run_id} changed while its Mac results were being verified")
    if run["conclusion"] != "success":
        raise ValueError(f"First-pass run {run_id} did not succeed; resolve its failed or cancelled checks")
    require_first_gate(jobs, base)
    return macos_verified(jobs, run_id, qa_required)


def macos_preview(repository, branch, number, head, revision):
    """Pin a branch or an open same-repository nightly PR without reading CI status."""
    if not branch.startswith("refs/heads/") or not exact_revision(head):
        raise ValueError("Early macOS packages require a branch dispatch and an exact head SHA")
    if not number:
        if head != revision:
            raise ValueError("Without a PR number, dispatch the candidate branch at its exact head")
        return head
    if not re.fullmatch(r"[1-9][0-9]{0,8}", number):
        raise ValueError("Early macOS packages require a valid pull request number")
    pr = github_json(f"repos/{repository}/pulls/{number}")
    if (
        pr["state"] != "open"
        or (pr["head"].get("repo") or {}).get("full_name") != repository
        or pr["head"]["sha"] != head
        or pr["base"]["ref"] != "nightly"
    ):
        raise ValueError("Early macOS packages require the current head of an open same-repository nightly PR")
    return head


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    compare_parser = commands.add_parser("compare")
    compare_parser.add_argument("--base", required=True)
    compare_parser.add_argument("--head", required=True)
    compare_parser.add_argument("--output", required=True, type=Path)
    promote_parser = commands.add_parser("promote")
    promote_parser.add_argument("--output", required=True, type=Path)
    reuse_parser = commands.add_parser("reuse-macos")
    reuse_parser.add_argument("--output", required=True, type=Path)
    providers_parser = commands.add_parser("providers")
    providers_parser.add_argument("--output", required=True, type=Path)
    preview_parser = commands.add_parser("macos-preview")
    preview_parser.add_argument("--output", required=True, type=Path)
    select_parser = commands.add_parser("select")
    select_parser.add_argument("--stage", choices=("first", "second", "standard"), required=True)
    select_parser.add_argument("--plan", required=True, type=Path)
    select_parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    if args.command == "compare":
        import fleetworks_verify

        if not all(fleetworks_verify.valid_sha(value) for value in (args.base, args.head)):
            parser.error("Comparison requires exact, nonzero base and head SHAs")
        fleetworks_verify.checkout_head(args.head)
        plan = compare(fleetworks_verify, args.base, args.head)
        args.output.write_text(json.dumps(plan), encoding="utf-8")
    elif args.command == "promote":
        try:
            base, base_ref, first_run = promote(
                os.environ["GITHUB_REPOSITORY"], os.environ["GITHUB_REF"], os.environ["PR_NUMBER"],
                os.environ["EXPECTED_HEAD"], os.environ["FLEETWORKS_HEAD"], os.environ["STANDARD_BASE"],
                os.environ["COMPONENTS"],
            )
        except (ValueError, subprocess.SubprocessError) as error:
            raise SystemExit(str(error)) from error
        with args.output.open("a", encoding="utf-8") as output:
            print(f"base={base}", file=output)
            print(f"base_ref={base_ref}", file=output)
            print(f"first_run_id={first_run}", file=output)
        with Path(os.environ["GITHUB_STEP_SUMMARY"]).open("a", encoding="utf-8") as summary:
            print(f"The required gate passed in first-pass run {first_run}.", file=summary)
    elif args.command == "reuse-macos":
        first_run = os.environ["FIRST_RUN_ID"]
        try:
            qa_required = os.environ.get("MACOS_QA_REQUIRED")
            if qa_required not in {"true", "false"}:
                raise ValueError("MACOS_QA_REQUIRED must be true or false")
            reused = reuse_macos(
                os.environ["GITHUB_REPOSITORY"], os.environ["GITHUB_REF"], os.environ["PR_NUMBER"],
                os.environ["EXPECTED_HEAD"], os.environ["EXPECTED_BASE"], first_run, qa_required == "true",
            )
        except (ValueError, subprocess.SubprocessError) as error:
            raise SystemExit(str(error)) from error
        with args.output.open("a", encoding="utf-8") as output:
            print(f"reused={json.dumps(reused)}", file=output)
        with Path(os.environ["GITHUB_STEP_SUMMARY"]).open("a", encoding="utf-8") as summary:
            if reused:
                print(f"Using the verified Intel and Apple Silicon checks from first-pass run {first_run}.", file=summary)
            else:
                print(f"First-pass run {first_run} lacks early Mac evidence. This pass will build the selected packages.", file=summary)
    elif args.command == "macos-preview":
        try:
            head = macos_preview(
                os.environ["GITHUB_REPOSITORY"], os.environ["GITHUB_REF"], os.environ["PR_NUMBER"],
                os.environ["EXPECTED_HEAD"], os.environ["GITHUB_SHA"],
            )
        except (ValueError, subprocess.SubprocessError) as error:
            raise SystemExit(str(error)) from error
        with args.output.open("a", encoding="utf-8") as output:
            print(f"head={head}", file=output)
    elif args.command == "providers":
        try:
            automatic, selected, runner = review_providers(
                os.environ["FLEETWORKS_STAGE"], os.environ["NIGHTLY_REVIEW"] == "true",
                os.environ["FORK_PR"] == "true", os.environ["REPOSITORY_CI_PROVIDER"],
                os.environ["REQUESTED_IMAGE_BUILDER"], os.environ["FIRST_PASS_PROVIDER"],
                os.environ["SECOND_PASS_PROVIDER"], os.environ["FIRST_PASS_IMAGE_BUILDER"],
                os.environ["SECOND_PASS_IMAGE_BUILDER"],
            )
        except ValueError as error:
            raise SystemExit(str(error)) from error
        with args.output.open("a", encoding="utf-8") as output:
            print(f"automatic={automatic}", file=output)
            print(f"selected={selected}", file=output)
            print(f"review_runner={runner}", file=output)
    else:
        plan = json.loads(args.plan.read_text(encoding="utf-8"))
        inbox_qa = os.environ.get("INBOX_QA_ELIGIBLE") == "true" and inbox_qa_affected(plan["scope"])
        selected = verification(
            args.stage, plan, inbox_qa=inbox_qa,
            early_macos=os.environ.get("EARLY_MACOS") == "true",
        )
        with args.output.open("a", encoding="utf-8") as output:
            for key, value in selected.items():
                encoded = value if isinstance(value, str) else json.dumps(value, separators=(",", ":"))
                print(f"{key}={encoded}", file=output)


if __name__ == "__main__":
    main()
