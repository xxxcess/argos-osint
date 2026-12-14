#!/usr/bin/env python3
"""Plan, run local checks, or dispatch hosted Fleetworks verification."""

import argparse
import json
import os
import platform
import re
import shlex
import subprocess
import sys
import time
from pathlib import Path

PRIMARY_SCOPES = frozenset({"server", "storage", "compose", "queue"})
ALL_SCOPES = PRIMARY_SCOPES | {"desktop", "local_backend", "bert", "web", "web_dev", "images"}
BACKEND_IMAGES = frozenset({"runtime", "surrealdb", "search-index"})
RUST_IMAGES = frozenset({"runtime", "search-index"})
ALL_IMAGES = BACKEND_IMAGES | {"web"}
BERT_ONLY_PATHS = {".github/workflows/atlas-bert.yml"}
BERT_SHARED_PATHS = {
    "services/api-host/src/classifier_service.rs",
    "services/api-host/src/classifier_train.rs",
    "crates/argos-api-host/src/classifier_service.rs",
    "crates/argos-api-host/src/classifier_train.rs",
    "crates/argos-osint-core/tests/adversarial_classifier_runtime.rs",
    "deploy/compose.atlas.yml",
}
BERT_SHARED_PREFIXES = (
    "crates/argos-osint-core/src/classifier/",
    "crates/argos-osint-core/src/atlas_classify",
    "crates/argos-osint-core/src/storage/classifier_",
    "crates/argos-osint-core/tests/classifier_",
    "crates/argos-osint-core/tests/fixtures/classifier/",
    "crates/argos-osint-core/tests/storage_classifier_",
)
SHARED_PRIMARY_PATHS = {"Cargo.lock", "Cargo.toml", "rust-toolchain.toml", "scripts/agent_cargo.py"}
SHARED_PRIMARY_PREFIXES = (
    ".cargo/", "crates/fleetworks-contracts/",
)
WORKSTATION_PREFIXES = ("crates/fleetworks-workstation/", "crates/fleetworks-workspace/")
WEB_BUILD_PATHS = {
    ".github/workflows/intel-web.yml", ".node-version", ".nvmrc", "package.json", "pnpm-lock.yaml",
    "pnpm-workspace.yaml", "tsconfig.json", "playwright.config.ts", "scripts/check_web_build.mjs",
    "scripts/serve_web.mjs",
    "apps/web-desktop/server.mjs",
}
SERVER_PREFIXES = (
    "services/api-host/",
    "crates/argos-api-host/",
    "crates/argos-osint-api/",
    "crates/argos-osint-core/",
    "services/",
)
SERVER_STORAGE_PATHS = {
    "services/api-host/Cargo.toml",
    "services/api-host/src/main.rs",
    "services/api-host/src/fleetworks.rs",
    "services/api-host/src/actor_seed.rs",
    "services/api-host/src/atlas_worker.rs",
    # Modules compiled only with the `embedded` feature: their unit tests run only in the
    # embedded lane, which only the storage scope selects.
    "services/api-host/src/inbox_qa_service.rs",
    "services/api-host/src/local_ipc.rs",
    "services/api-host/src/qa_model_assets.rs",
    "services/api-host/src/qa_worker.rs",
    "services/api-host/src/workstation_context.rs",
}
DESKTOP_PACKAGES = ("-p", "fleetworks-desktop", "-p", "fleetworks-workstation", "-p", "fleetworks-contracts")
EVENTS = ("push", "pull_request", "workflow_dispatch", "schedule")
COMPONENTS = ("auto", "native", "backend", "intel-web", "all")


def component_plan(components, scopes, images):
    """Explicit component selection shares this planner with automatic paths."""
    if components == "native":
        return {"desktop", "local_backend"}, set()
    if components == "backend":
        return set(ALL_SCOPES - {"desktop", "web", "web_dev"}), set(BACKEND_IMAGES)
    if components == "intel-web":
        return {"web", "images"}, {"web"}
    if components == "all":
        return set(ALL_SCOPES), set(ALL_IMAGES)
    return set(scopes), set(images)


def github_plan_outputs(scopes, images, full=False):
    """Serialize one validated scope plan for checks and artifact publication."""
    if not set(scopes) <= ALL_SCOPES or not set(images) <= ALL_IMAGES:
        raise ValueError("Unknown verification scope or production image target")
    if bool(images) != ("images" in scopes):
        raise ValueError("Image selection must agree with its verification scope")
    return {
        **{scope: str(scope in scopes).lower() for scope in sorted(ALL_SCOPES)},
        "full": str(full).lower(),
        "image_targets": ",".join(sorted(images)),
        "image_arch_json": json.dumps(["amd64", "arm64"]),
    }


def path_images(path):
    """Linux server image targets affected by one changed path."""
    if not path or path.endswith(".md"):
        return set()
    if path.startswith("tests/web/") or (
        path.startswith(("apps/web-desktop/", "packages/")) and "/__tests__/" in path
    ):
        return set()
    if path in SHARED_PRIMARY_PATHS or path.startswith(SHARED_PRIMARY_PREFIXES):
        return set(RUST_IMAGES)
    if path.startswith(WORKSTATION_PREFIXES):
        return set()
    if path.startswith("services/search-index/") or path in {"deploy/start-search-index.sh", "deploy/check-search.sh"}:
        return {"search-index"}
    if path == "deploy/start-surreal.sh":
        return {"surrealdb"}
    runtime_paths = ("crates/fleetworks-broker/", "crates/fleetworks-jobs/", *SERVER_PREFIXES)
    if path == "deploy/check-api.sh" or path.startswith(runtime_paths):
        return {"runtime"}
    if path in {"deploy/Dockerfile", "deploy/Dockerfile.dockerignore", "deploy/docker-bake.hcl"}:
        return set(ALL_IMAGES)
    if (
        path in WEB_BUILD_PATHS
        or path.startswith(("patches/", "apps/web-desktop/", "packages/"))
        or path == "eslint.config.mjs"
        or path.startswith("vitest")
    ):
        return {"web"}
    return set()


def raw_path_scopes(path):
    if not path or path.endswith(".md") or path == "scripts/fleetworks_doc_links.py":
        return set()
    if path.startswith(("docs/", ".planning/")) and path.endswith((".svg", ".html")):
        return set()
    if path.startswith("tools/atlas-bert/") or path in BERT_ONLY_PATHS:
        return {"bert"}
    if path in SHARED_PRIMARY_PATHS or path.startswith(SHARED_PRIMARY_PREFIXES):
        return PRIMARY_SCOPES | {"desktop", "local_backend"}
    if path.startswith(WORKSTATION_PREFIXES):
        return {"desktop", "local_backend"}
    if path.startswith("crates/fleetworks-broker/"):
        return {"server", "queue"}
    if path in {"scripts/test_surreal.py", "scripts/test_surreal_release.py", "scripts/surrealdb-release.json"}:
        return {"server", "storage", "queue"}
    if path == "scripts/fixtures/atlas_bert":
        return {"bert", "server", "queue", "web", "web_dev"}
    if path in {"scripts/fleetworks_network_smoke.py", "scripts/test_fleetworks_network_smoke.py"}:
        return {"server"}
    if path in {"scripts/fleetworks_local_backend_smoke.py", "scripts/test_fleetworks_local_backend_smoke.py"}:
        return {"local_backend"}
    if path in {"deploy/compose.yml", "deploy/compose.dev.yml", "deploy/check-web.mjs"}:
        return {"web", "web_dev", "compose"}
    if path in WEB_BUILD_PATHS or path.startswith("patches/"):
        return {"web", "web_dev", "compose"}
    if path.startswith(("tests/web/", "vitest")) or path == "eslint.config.mjs":
        return {"web"}

    scopes = {"bert"} if path in BERT_SHARED_PATHS or path.startswith(BERT_SHARED_PREFIXES) else set()
    if path.startswith("apps/fleetworks-desktop/"):
        return {"desktop", "local_backend"}
    if path.startswith("apps/web-desktop/__tests__/"):
        return {"web"}
    if path in {
        "scripts/fleetworks_native_verify.py",
        "scripts/test_fleetworks_native_verify.py",
    }:
        return {"desktop"}
    if path in {
        ".github/workflows/fleetworks-native.yml",
        ".github/workflows/fleetworks-native-linux.yml",
        "scripts/fleetworks_candidate.py",
        "scripts/test_fleetworks_candidate.py",
    }:
        return {"desktop", "local_backend"}
    if path.startswith("services/search-index/"):
        return {"server", "local_backend"}
    if path.startswith("apps/web-desktop/app/api/"):
        return {"web", "web_dev", "compose"}
    if path.startswith(("apps/web-desktop/app/", "packages/")) and not path.endswith(("/package.json", "/tsconfig.json")):
        return {"web"}
    if path.startswith(("apps/web-desktop/", "packages/")):
        return {"web", "web_dev"}
    if path in {"deploy/Dockerfile", "deploy/Dockerfile.dockerignore", "deploy/docker-bake.hcl"}:
        return scopes | {"server", "compose", "images"}
    if path.startswith("deploy/"):
        return scopes | {"server", "compose"}
    if path in SERVER_STORAGE_PATHS or path.startswith((
        "crates/fleetworks-jobs/",
        "crates/argos-osint-core/src/storage/", "crates/argos-osint-core/tests/storage_",
        "crates/argos-osint-core/src/intel_recon/brief_",
        # The seed parser's unit tests run only in the embedded storage lane.
        "crates/argos-osint-core/src/actor_catalog",
        # Embedded-only integration targets (`#![cfg(feature = "embedded")]`) run in that lane.
        # shortcut: the whole API crate selects it, not only its embedded-gated files; narrow
        # this when the lane's cost matters more than catching API changes.
        "crates/argos-osint-api/", "services/api-host/tests/",
    )):
        return scopes | {"server", "storage", "queue", "local_backend"}
    if path.startswith(SERVER_PREFIXES) or path == "scripts/fleetworks_atlas_smoke.py":
        extra = {"local_backend"} if path.startswith(SERVER_PREFIXES) else set()
        return scopes | {"server", "queue"} | extra

    # A pull request runs only lanes named by its changed paths. Documentation and
    # standalone policy helpers that do not affect build/test workflows return no
    # lane scopes; edits to core workflows or the planner/release scripts fall
    # through to ALL_SCOPES below.
    if path.startswith((
        ".opencode/",
        ".agents/",
        "scripts/fleetworks_candidate",
        "scripts/test_fleetworks_candidate",
    )) or path in {
        ".github/workflows/mutation.yml",
        ".github/workflows/datasets.yml",
        ".github/workflows/commit-policy.yml",
        ".github/workflows/ui-visual-review.yml",
        ".github/scripts/ui_visual_review.py",
        ".github/scripts/test_ui_visual_review.py",
        ".gitignore",
        "release-please-config.json",
        ".release-please-manifest.json",
        "scripts/fleetworks_config_reset.py",
        "scripts/test_fleetworks_config_reset.py",
        "scripts/fleetworks_reset_local_data.py",
        "scripts/test_fleetworks_reset_local_data.py",
        "scripts/release_check.mjs",
    }:
        return set()

    # Unknown code/build inputs must not turn into an empty successful plan.
    # Explicit policy-only helpers above are still tested by the scope job.
    return set(ALL_SCOPES)


def path_scopes(path):
    scopes = raw_path_scopes(path)
    if path_images(path):
        scopes = set(scopes)
        scopes.add("images")
    return scopes


def git_paths(*args, cwd=None):
    raw = subprocess.check_output(["git", *args], stderr=subprocess.DEVNULL, cwd=cwd)
    return map(os.fsdecode, raw.split(b"\0"))


def valid_sha(value):
    return re.fullmatch(r"[0-9a-f]{40}", value) and value != "0" * 40


def images_for(path):
    selected = path_images(path)
    if selected or "images" not in path_scopes(path):
        return selected
    return set(ALL_IMAGES)


def select_scopes(event, base, head, *, worktree=False):
    scopes, _images, reason = select_plan(event, base, head, worktree=worktree)
    return scopes, reason


def select_plan(event, base, head, *, worktree=False, root=None):
    if event in {"workflow_dispatch", "schedule"} or not valid_sha(base):
        return ALL_SCOPES, set(ALL_IMAGES), "No comparison requested or available"
    separator = "..." if event == "pull_request" else ".."
    diff = ("diff", "--name-only", "--no-renames", "-z")
    scopes = set()
    images = set()
    try:
        for path in git_paths(*diff, f"{base}{separator}{head}", "--", cwd=root):
            scopes.update(path_scopes(path))
            images.update(images_for(path))
        if worktree:
            for path in git_paths(*diff, "HEAD", "--", cwd=root):
                scopes.update(path_scopes(path))
                images.update(images_for(path))
            for path in git_paths("ls-files", "--others", "--exclude-standard", "-z", cwd=root):
                scopes.update(path_scopes(path))
                images.update(images_for(path))
    except (OSError, subprocess.CalledProcessError):
        return ALL_SCOPES, set(ALL_IMAGES), "Git comparison unavailable"
    return scopes, images, None


def checkout_head(expected):
    try:
        actual = subprocess.check_output(
            ["git", "rev-parse", "--verify", "HEAD"], text=True, stderr=subprocess.DEVNULL
        ).strip()
    except (OSError, subprocess.CalledProcessError) as error:
        raise ValueError("Unable to read the checked-out Git commit") from error
    if expected is not None and expected != actual:
        raise ValueError("Checkout does not match the requested head")
    return actual


def run(command, *, env=None):
    print(f"$ {shlex.join(command)}", flush=True)
    try:
        return subprocess.run(command, env=env, check=False).returncode
    except OSError as error:
        print(error, file=sys.stderr)
        return 1


def run_local(scopes, comparison=None):
    checks = [
        ["git", "diff", "--check"],
        ["git", "diff", "--cached", "--check"],
        [sys.executable, "scripts/fleetworks_doc_links.py"],
        [sys.executable, "-B", "-m", "unittest", "discover", "-s", "scripts", "-p", "test_fleetworks_*.py"],
        ["node", "scripts/release_check.mjs", "versions"],
        ["node", "--test", *(str(path) for path in sorted(Path(".opencode/tests").glob("*.test.mjs")))],
    ]
    if comparison:
        checks.insert(0, ["git", "diff", "--check", comparison])
    if "desktop" in scopes:
        host_system = platform.system()
        host_machine = platform.machine().lower()
        desktop_checks = [
            ["cargo", "fmt", *DESKTOP_PACKAGES, "--", "--check"],
            [sys.executable, "scripts/agent_cargo.py", "clippy", "--locked", *DESKTOP_PACKAGES, "--all-targets", "--", "-D", "warnings"],
            [sys.executable, "scripts/agent_cargo.py", "test", "--locked", *DESKTOP_PACKAGES, "--", "--test-threads=1"],
        ]
        if host_system == "Darwin":
            checks.extend(desktop_checks)
        elif host_system == "Linux" and host_machine in ("x86_64", "amd64"):
            checks.extend(desktop_checks)
            print("Desktop checks are running for Linux x86_64; macOS desktop lanes remain pending on this host.", flush=True)
        else:
            print("Desktop checks are pending on the selected macOS and Linux x86_64 lanes; this host cannot provide desktop evidence.", flush=True)
    if "web" in scopes:
        checks.extend(["pnpm", command] for command in ("typecheck", "lint", "test"))
    if scopes:
        print(f"Hosted gates still required: {', '.join(sorted(scopes))}", flush=True)
    for command in checks:
        status = run(command)
        if status:
            return status
    return 0


def timed(phase, command):
    start = time.monotonic()
    status = run(command)
    elapsed = round(time.monotonic() - start, 3)
    print(f"{phase}: {elapsed:.3f}s (exit {status})", flush=True)
    if directory := os.environ.get("RUNNER_TEMP"):
        record = {
            "phase": phase, "seconds": elapsed, "exit": status, "system": platform.system(),
            "machine": platform.machine(), "revision": os.environ.get("FLEETWORKS_HEAD"),
        }
        with (Path(directory) / "fleetworks-timings.jsonl").open("a", encoding="utf-8") as output:
            print(json.dumps(record), file=output)
    return status


def dispatch(args, head):
    command = ["gh", "workflow", "run", "fleetworks.yml", f"--ref={args.ref}", "-f", f"mode={args.mode}", "-f", f"head={head}"]
    if args.mode == "pr":
        if not valid_sha(args.base):
            raise ValueError("A scoped dispatch needs an exact --base commit SHA")
        command.extend(["-f", f"base={args.base}"])
    return run(command)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    import fleetworks_native_verify

    fleetworks_native_verify.add_parser(commands)
    host = commands.add_parser("platform", help="report physical host targets without building or starting services")
    host.add_argument("--format", choices=("rust", "docker", "json"), default="json")
    for name, help_text, default_event in (
        ("plan", "print selected scopes without running their checks", "push"),
        ("local", "run local checks for selected scopes and working changes", "push"),
        ("pr", "select the hosted checks for a push or PR comparison", "pull_request"),
        ("full", "select every hosted check", "workflow_dispatch"),
    ):
        mode = commands.add_parser(name, help=help_text)
        mode.add_argument("--event", choices=EVENTS, default=default_event)
        mode.add_argument("--base", default="", metavar="SHA", help="comparison commit, or omit to select all")
        mode.add_argument("--head", metavar="SHA", help="expected checkout commit, defaulting to HEAD")
        mode.add_argument("--components", choices=COMPONENTS, default="auto", help="explicit selection; native always selects both Mac app lanes")
        if name != "local":
            mode.add_argument("--github-output", type=Path, help="append Boolean scope outputs for GitHub Actions")
            mode.add_argument("--json-output", type=Path, help="write the exact source/scope plan for channel packaging")
    remote = commands.add_parser("dispatch", help="explicitly start a GitHub Actions workflow run")
    remote.add_argument("mode", choices=("pr", "full"))
    remote.add_argument("--ref", required=True, help="remote branch or tag at the checked-out commit")
    remote.add_argument("--head", metavar="SHA", help="expected checkout commit, defaulting to HEAD")
    remote.add_argument("--base", default="", metavar="SHA", help="required exact comparison commit for pr")
    timer = commands.add_parser("timed", help="execute a command and record a CI phase duration")
    timer.add_argument("--phase", required=True)
    timer.add_argument("argv", nargs=argparse.REMAINDER)
    args = parser.parse_args()

    try:
        if args.command == "native-ui":
            return fleetworks_native_verify.execute(args)
        if args.command == "platform":
            import fleetworks_platform

            print(fleetworks_platform.format_platform(fleetworks_platform.detect(), args.format))
            return 0
        if args.command == "timed":
            command = args.argv[1:] if args.argv[:1] == ["--"] else args.argv
            if not command:
                raise ValueError("A timed phase needs a command")
            return timed(args.phase, command)
        actual = checkout_head(args.head)
        if args.command == "dispatch":
            return dispatch(args, actual)
        event = "workflow_dispatch" if args.command == "full" else args.event
        scopes, images, reason = select_plan(event, args.base, actual, worktree=args.command == "local")
        scopes, images = component_plan(args.components, scopes, images)
        if reason and args.components == "auto":
            print(f"{reason}. Selecting all scopes.")
        full = args.components in {"backend", "all"} or (args.command == "full" and args.components == "auto")
        arches = ["amd64", "arm64"]
        if output_path := getattr(args, "json_output", None):
            output_path.write_text(json.dumps({
                "format": 1, "head": actual, "event": event, "base": args.base,
                "scopes": sorted(scopes), "image_targets": sorted(images),
                "image_arches": arches, "full": full, "components": args.components,
                "reason": reason,
            }, sort_keys=True, indent=2) + "\n", encoding="utf-8")
        if output_path := getattr(args, "github_output", None):
            with output_path.open("a", encoding="utf-8") as output:
                for key, value in github_plan_outputs(scopes, images, full).items():
                    print(f"{key}={value}", file=output)
        selected = ", ".join(sorted(scopes)) or "no runtime scopes selected"
        built = ", ".join(sorted(images)) or "no server images"
        print(f"{actual}: {selected}; server images: {built}", flush=True)
        if args.command == "local":
            separator = "..." if event == "pull_request" else ".."
            return run_local(scopes, f"{args.base}{separator}{actual}" if reason is None else None)
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
