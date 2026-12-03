#!/usr/bin/env python3
"""Select Fleetworks PR lanes without changing the source-bound release plan."""

import argparse
import json
import os
import re
import subprocess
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
    ".github/scripts/fleetworks_ci.py": {"desktop", "local_backend"},
    ".github/scripts/test_fleetworks_ci.py": {"desktop", "local_backend"},
    "scripts/depot_native_ci.py": {"desktop", "local_backend"},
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


def verification(stage, plan, *, inbox_qa=False):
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
    desktop_macos = desktop and stage != "first"
    qa_packs = []
    if desktop_linux:
        qa_packs.append({"runner": "ubuntu-24.04", "target": "x86_64-unknown-linux-gnu"})
    if desktop_macos:
        qa_packs.extend(macos_preview_matrix("both"))
    return {
        **{name: name in scopes for name in sorted(SCOPES)},
        "desktop_linux": desktop_linux,
        # The Linux package exercises HTTP/IPC parity. The Mac app gate covers
        # client changes, so a companion-only change needs the Linux package.
        "core_native_linux": desktop_linux and companion and not desktop,
        "desktop_macos": desktop_macos,
        "inbox_qa": inbox_qa_smoke,
        "inbox_qa_packs": qa_packs,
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


def exact_revision(value):
    return isinstance(value, str) and bool(re.fullmatch(r"(?!0{40}$)[a-f0-9]{40}", value))


def github_json(*arguments):
    return json.loads(subprocess.check_output(["gh", "api", *arguments], text=True))


def promote(repository, branch, number, head, revision, standard_base, components):
    """Accept only an exact open PR with a green first pass for its current base."""
    if (
        not re.fullmatch(r"[1-9][0-9]{0,8}", number)
        or not exact_revision(head)
        or head != revision
        or standard_base
        or components != "auto"
    ):
        raise ValueError("Second pass requires an open PR number and exact branch head; omit base and components")
    pr = github_json(f"repos/{repository}/pulls/{number}")
    source, destination = pr["head"], pr["base"]
    if (
        pr["state"] != "open"
        or (source.get("repo") or {}).get("full_name") != repository
        or source["sha"] != head
        or f"refs/heads/{source['ref']}" != branch
        or destination["ref"] not in {"dev", "nightly", "main"}
        or not exact_revision(destination["sha"])
    ):
        raise ValueError("Dispatch the open same-repository PR branch at its current exact head")
    base = destination["sha"]
    runs = github_json(
        "--method", "GET", f"repos/{repository}/actions/workflows/fleetworks.yml/runs",
        "-f", "event=pull_request", "-f", f"head_sha={head}", "-f", "per_page=100",
    )["workflow_runs"]
    latest = next((
        run for run in runs
        if any(
            record["number"] == int(number) and record["base"]["sha"] == base
            for record in run["pull_requests"]
        )
    ), None)
    if latest is None or latest["conclusion"] != "success":
        raise ValueError("The latest first pass must succeed for this PR, head, and base before second pass")
    return base, destination["ref"], latest["id"]


def macos_preview(repository, branch, number, head, revision):
    """Pin a branch or the exact head of an open or merged same-repository nightly PR."""
    if not branch.startswith("refs/heads/") or not exact_revision(head):
        raise ValueError("Early macOS packages require a branch dispatch and an exact head SHA")
    if not number:
        if head != revision:
            raise ValueError("Without a PR number, dispatch the candidate branch at its exact head")
        return head
    nightly_pull_request(repository, number, head, allow_merged=True)
    return head


def nightly_pull_request(repository, number, head, *, allow_merged=False):
    if not re.fullmatch(r"[1-9][0-9]{0,8}", number):
        raise ValueError("A valid pull request number is required")
    pr = github_json(f"repos/{repository}/pulls/{number}")
    merged = (
        allow_merged
        and pr["state"] == "closed"
        and pr.get("merged") is True
        and exact_revision(pr.get("merge_commit_sha"))
        and (pr["base"].get("repo") or {}).get("full_name") == repository
    )
    if (
        (pr["state"] != "open" and not merged)
        or (pr["head"].get("repo") or {}).get("full_name") != repository
        or pr["head"]["sha"] != head
        or pr["base"]["ref"] != "nightly"
    ):
        state = "open or merged" if allow_merged else "open"
        raise ValueError(f"Use the current head of an {state} same-repository nightly PR")
    return pr


def supplemental_base(repository, branch, number, head):
    if not branch.startswith("refs/heads/") or not exact_revision(head):
        raise ValueError("Supplemental review requires a branch dispatch and an exact head SHA")
    base = nightly_pull_request(repository, number, head)["base"].get("sha")
    if not exact_revision(base):
        raise ValueError("Supplemental review requires an exact nightly base SHA")
    return base


def amd64_review_images(planner, base, head):
    scope = compare(planner, base, head)
    matrix = verification("first", {"scope": scope})["review_image_matrix"]
    if not matrix:
        raise ValueError("No first-pass Linux AMD64 image checks are affected for this PR")
    return matrix


def macos_preview_matrix(selection):
    if selection == "macos-26":
        return [{"target": "aarch64-apple-darwin", "runner": "macos-26"}]
    if selection in ("", "both"):
        targets = MACOS_RUNNERS
    elif selection in MACOS_RUNNERS:
        targets = (selection,)
    else:
        raise ValueError("Early macOS packages require a supported target")
    return [{"target": target, "runner": MACOS_RUNNERS[target]} for target in targets]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    compare_parser = commands.add_parser("compare")
    compare_parser.add_argument("--base", required=True)
    compare_parser.add_argument("--head", required=True)
    compare_parser.add_argument("--output", required=True, type=Path)
    promote_parser = commands.add_parser("promote")
    promote_parser.add_argument("--output", required=True, type=Path)
    providers_parser = commands.add_parser("providers")
    providers_parser.add_argument("--output", required=True, type=Path)
    preview_parser = commands.add_parser("macos-preview")
    preview_parser.add_argument("--output", required=True, type=Path)
    supplemental_parser = commands.add_parser("supplemental-source")
    supplemental_parser.add_argument("--output", required=True, type=Path)
    images_parser = commands.add_parser("amd64-review-images")
    images_parser.add_argument("--base", required=True)
    images_parser.add_argument("--head", required=True)
    images_parser.add_argument("--output", required=True, type=Path)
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
        except (ValueError, subprocess.CalledProcessError) as error:
            raise SystemExit(str(error)) from error
        with args.output.open("a", encoding="utf-8") as output:
            print(f"base={base}", file=output)
            print(f"base_ref={base_ref}", file=output)
        with Path(os.environ["GITHUB_STEP_SUMMARY"]).open("a", encoding="utf-8") as summary:
            print(f"Second pass follows successful first-pass run {first_run}.", file=summary)
    elif args.command == "macos-preview":
        try:
            head = macos_preview(
                os.environ["GITHUB_REPOSITORY"], os.environ["GITHUB_REF"], os.environ["PR_NUMBER"],
                os.environ["EXPECTED_HEAD"], os.environ["GITHUB_SHA"],
            )
            matrix = macos_preview_matrix(os.environ.get("MACOS_PREVIEW_TARGET", ""))
        except (ValueError, subprocess.CalledProcessError) as error:
            raise SystemExit(str(error)) from error
        with args.output.open("a", encoding="utf-8") as output:
            print(f"head={head}", file=output)
            print(f"matrix={json.dumps(matrix, separators=(',', ':'))}", file=output)
    elif args.command == "supplemental-source":
        head = os.environ["EXPECTED_HEAD"]
        try:
            base = supplemental_base(os.environ["GITHUB_REPOSITORY"], os.environ["GITHUB_REF"],
                                     os.environ["PR_NUMBER"], head)
        except (ValueError, subprocess.CalledProcessError) as error:
            raise SystemExit(str(error)) from error
        with args.output.open("a", encoding="utf-8") as output:
            print(f"head={head}", file=output)
            print(f"base={base}", file=output)
    elif args.command == "amd64-review-images":
        import fleetworks_verify

        if not all(exact_revision(value) for value in (args.base, args.head)):
            parser.error("Image comparison requires exact base and head SHAs")
        try:
            matrix = amd64_review_images(fleetworks_verify, args.base, args.head)
        except ValueError as error:
            raise SystemExit(str(error)) from error
        with args.output.open("a", encoding="utf-8") as output:
            print(f"matrix={json.dumps(matrix, separators=(',', ':'))}", file=output)
    elif args.command == "providers":
        try:
            automatic, selected = build_providers(os.environ["REPOSITORY_CI_PROVIDER"],
                                                  os.environ["REQUESTED_IMAGE_BUILDER"])
        except ValueError as error:
            raise SystemExit(str(error)) from error
        with args.output.open("a", encoding="utf-8") as output:
            print(f"automatic={automatic}", file=output)
            print(f"selected={selected}", file=output)
    else:
        plan = json.loads(args.plan.read_text(encoding="utf-8"))
        inbox_qa = os.environ.get("INBOX_QA_ELIGIBLE") == "true" and inbox_qa_affected(plan["scope"])
        selected = verification(args.stage, plan, inbox_qa=inbox_qa)
        with args.output.open("a", encoding="utf-8") as output:
            for key, value in selected.items():
                encoded = value if isinstance(value, str) else json.dumps(value, separators=(",", ":"))
                print(f"{key}={encoded}", file=output)


if __name__ == "__main__":
    main()
