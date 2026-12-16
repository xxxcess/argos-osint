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


def image_matrix(targets, compose):
    if not targets:
        return []
    return [
        {
            "arch": arch,
            "runner": runner,
            "targets": ",".join(sorted(targets)),
            "compose": compose,
        }
        for arch, (runner, _, _) in ARCHITECTURES.items()
    ]


def review_image_matrix(images, scopes, *, publish, full):
    """Select builds for smoke without adding verification targets to publication."""
    if publish and images:
        return []
    if not images and "compose" in scopes:
        targets = BACKEND_IMAGES | ({"web"} if "web" in scopes else set())
        images = image_matrix(targets, True)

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
    """Select all affected architectures together while leaving release publication inputs intact."""
    scope = plan["scope"]
    scopes = set(scope["scopes"])
    targets = set(scope["image_targets"])
    if stage not in {"review", "standard"}:
        raise ValueError(f"Unknown verification stage {stage!r}")
    images = image_matrix(targets, "compose" in scopes)
    full = stage == "standard" and scope["full"]
    # A Web target must not suppress the standalone backend Compose smoke
    # when a PR changes both the Web package and the deployment definition.
    smoke_images = images
    if stage == "review" and targets == {"web"} and "compose" in scopes and scopes & {"server", "storage", "queue"}:
        smoke_images = image_matrix(BACKEND_IMAGES | targets, True)
    review_images = review_image_matrix(smoke_images, scopes, publish=plan.get("publish", False), full=full)
    if not images:
        scopes.discard("images")
    inbox_qa_release = stage == "standard" and plan.get("inbox_qa", False)
    inbox_qa_smoke = inbox_qa or inbox_qa_release
    desktop = "desktop" in scopes or inbox_qa_smoke
    companion = "local_backend" in scopes or inbox_qa_smoke
    # Only branch builds and explicit standard previews package native apps.
    desktop_linux = stage == "standard" and (desktop or companion)
    desktop_macos = stage == "standard" and desktop
    return {
        **{name: name in scopes for name in sorted(SCOPES)},
        "desktop_linux": desktop_linux,
        # The Linux package exercises HTTP/IPC parity. The Mac app gate covers
        # client changes, so a companion-only change needs the Linux package.
        "core_native_linux": desktop_linux and companion and not desktop,
        "desktop_macos": desktop_macos,
        "inbox_qa": inbox_qa_smoke and (desktop_linux or desktop_macos),
        "backend_matrix": backend_matrix(ARCHITECTURES),
        "backend_arch": "both",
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
                     review_provider="", review_builder=""):
    """Select review compute independently from the standard or release provider."""
    automatic, selected = build_providers(repository_provider, requested_builder)
    if fork:
        return automatic, selected, "github"
    if not nightly_review or stage == "standard":
        return automatic, selected, "depot" if repository_provider == "depot" else "github"
    provider = review_provider or "depot"
    if provider not in {"github", "depot"}:
        raise ValueError("FLEETWORKS_REVIEW_PROVIDER must be github, depot, or unset")
    if review_builder not in {"", "buildx", "depot"}:
        raise ValueError("FLEETWORKS_REVIEW_IMAGE_BUILDER must be buildx, depot, or unset")
    selected = (
        requested_builder if requested_builder not in ("", "auto")
        else review_builder or ("depot" if provider == "depot" else "buildx")
    )
    return automatic, selected, provider


def exact_revision(value):
    return isinstance(value, str) and bool(re.fullmatch(r"(?!0{40}$)[a-f0-9]{40}", value))


def github_json(*arguments, timeout=None):
    return json.loads(subprocess.check_output(["gh", "api", *arguments], text=True, timeout=timeout))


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
    providers_parser = commands.add_parser("providers")
    providers_parser.add_argument("--output", required=True, type=Path)
    preview_parser = commands.add_parser("macos-preview")
    preview_parser.add_argument("--output", required=True, type=Path)
    select_parser = commands.add_parser("select")
    select_parser.add_argument("--stage", choices=("review", "standard"), required=True)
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
                os.environ["REQUESTED_IMAGE_BUILDER"], os.environ["REVIEW_PROVIDER"],
                os.environ["REVIEW_IMAGE_BUILDER"],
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
        selected = verification(args.stage, plan, inbox_qa=inbox_qa)
        with args.output.open("a", encoding="utf-8") as output:
            for key, value in selected.items():
                encoded = value if isinstance(value, str) else json.dumps(value, separators=(",", ":"))
                print(f"{key}={encoded}", file=output)


if __name__ == "__main__":
    main()
