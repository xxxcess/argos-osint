#!/usr/bin/env python3
"""Plan, run local checks, or dispatch hosted Fleetworks verification."""

import argparse
import hashlib
import json
import os
import platform
import re
import shlex
import stat
import struct
import subprocess
import sys
import time
from pathlib import Path, PurePosixPath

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
    ".cargo/", "crates/fleetworks-contracts/", "crates/fleetworks-bbk-contracts/",
)
WORKSTATION_PREFIXES = ("crates/fleetworks-workstation/", "crates/fleetworks-workspace/")
WEB_BUILD_PATHS = {
    ".github/workflows/intel-web.yml", ".node-version", ".nvmrc", "package.json", "pnpm-lock.yaml",
    "pnpm-workspace.yaml", "tsconfig.json", "scripts/check_web_build.mjs",
    "scripts/serve_web.mjs",
    "apps/web-desktop/server.mjs",
}
WEB_UNIT_TEST_PATHS = {"vitest.config.ts", "vitest.mocks.tsx", "vitest.setup.tsx", "vitest.test-support.tsx"}
SERVER_PREFIXES = (
    "services/api-host/",
    "crates/argos-api-host/",
    "crates/argos-osint-api/",
    "crates/argos-osint-core/",
    "crates/fleetworks-bbk-engine/",
    "crates/fleetworks-vigil-runtime/",
    "services/",
)
RUNTIME_INTEGRATION_TEST_PREFIXES = (
    "crates/argos-osint-api/tests/",
    "crates/argos-osint-core/tests/storage_",
    "crates/fleetworks-jobs/tests/",
    "services/api-host/tests/",
)
READINESS_DIR = ".planning/2026-12-15-fleetworks-readiness"
READINESS_RECORDS = {f"{READINESS_DIR}/{name}" for name in ("development-results.json", "gates.json", "ledger.json")}
HOSTED_PYTHON_TEST_DIRS = {
    ".github/scripts", READINESS_DIR, "tools/bbk-trainer/neural", "tools/dataset-evaluation",
    "tools/dataset-scenarios", "tools/watch-trainer",
}
SERVER_STORAGE_PATHS = {
    "services/api-host/Cargo.toml",
    "services/api-host/src/main.rs",
    "crates/argos-osint-core/src/watch.rs",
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
REQUIRED_MODEL_ASSETS = ("dense", "vigil", "bbk", "assistant")
# The format-2 offline distribution retains every model. New minimal installers
# have independent inventories and may not contain any external model packs.
PRODUCT_MODEL_ASSETS = {"combined": REQUIRED_MODEL_ASSETS, "venture": (), "bbk": (), "vigil": ()}
PRODUCT_PREFIXES = {
    "bbk": ("apps/fleetworks-bbk/", "crates/fleetworks-bbk-engine/", "crates/fleetworks-bbk-contracts/"),
    "vigil": ("apps/fleetworks-vigil/", "crates/fleetworks-vigil-"),
    "venture": ("apps/fleetworks-desktop/", "crates/fleetworks-updater/", *WORKSTATION_PREFIXES),
}
SUITE_SHARED = ("crates/fleetworks-launch/", "crates/fleetworks-ui/", "assets/brand/")
ASSISTANT_WORKER_REL = "bin/fleetworks-assistant-bert"
PACKAGE_TARGETS = {
    "linux-x86_64": {
        "rust_target": "x86_64-unknown-linux-gnu",
        "platform": "linux",
        "architectures": frozenset({"x86_64", "amd64"}),
        "desktop": "bin/fleetworks-desktop",
        "companion": "bin/argos-api-host",
        "inbox_pack": "share/fleetworks/resources/inbox-qa-pack",
        "binary_format": "elf",
        "machine": 62,
    },
    "macos-x86_64": {
        "rust_target": "x86_64-apple-darwin",
        "platform": "macos",
        "architectures": frozenset({"x86_64", "amd64"}),
        "desktop": "Contents/MacOS/fleetworks-desktop",
        "companion": "Contents/MacOS/argos-api-host",
        "inbox_pack": "Contents/Resources/inbox-qa-pack",
        "binary_format": "mach",
        "machine": 0x01000007,
    },
    "macos-aarch64": {
        "rust_target": "aarch64-apple-darwin",
        "platform": "macos",
        "architectures": frozenset({"arm64", "aarch64"}),
        "desktop": "Contents/MacOS/fleetworks-desktop",
        "companion": "Contents/MacOS/argos-api-host",
        "inbox_pack": "Contents/Resources/inbox-qa-pack",
        "binary_format": "mach",
        "machine": 0x0100000C,
    },
}
RUST_TO_PACKAGE_TARGET = {spec["rust_target"]: label for label, spec in PACKAGE_TARGETS.items()}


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
    ) or path == "playwright.config.ts" or path in WEB_UNIT_TEST_PATHS:
        return set()
    # The runtime Dockerfile builds the server binary; the selected backend
    # suites own these integration targets. Search tests still need their image lane.
    if path.endswith(".rs") and path.startswith(RUNTIME_INTEGRATION_TEST_PREFIXES):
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


# readiness.yml independently recomputes these exact samples in test_measurements.py.
# Keep new filenames on the full fallback until they have a dedicated check.
MEASUREMENT_RECORDS = {
    f".planning/2026-12-15-fleetworks-readiness/{name}"
    for name in ("scheduler-comparison.json", "queued-admission-samples.json", "source-open-results.json")
}


def raw_path_scopes(path):
    # Dedicated product previews run without the combined workstation or trainer.
    if path.startswith(("apps/fleetworks-bbk/", "apps/fleetworks-vigil/")):
        return set()
    if path.startswith((*SUITE_SHARED[:2], "crates/fleetworks-updater/")):
        return {"desktop", "local_backend"}
    if path in MEASUREMENT_RECORDS:
        return set()
    if not path or path.endswith(".md") or path == "scripts/fleetworks_doc_links.py":
        return set()
    if path.startswith(("docs/", ".planning/")) and path.endswith((".svg", ".html")):
        return set()
    # These inputs have their own path-filtered checks or run in the Fleetworks
    # scope job before it selects any build or image lanes.
    directory, _, filename = path.rpartition("/")
    if path in READINESS_RECORDS or filename.endswith(".py") and (
        directory == "scripts" and filename.startswith("test_fleetworks_")
        or directory in HOSTED_PYTHON_TEST_DIRS and filename.startswith("test_")
    ):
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
    if path == "scripts/fleetworks_network_smoke.py":
        return {"server"}
    if path == "scripts/fleetworks_local_backend_smoke.py":
        return {"local_backend"}
    if path in {"deploy/compose.yml", "deploy/compose.dev.yml", "deploy/check-web.mjs"}:
        return {"web", "web_dev", "compose"}
    if path in WEB_BUILD_PATHS or path.startswith("patches/"):
        return {"web", "web_dev", "compose"}
    if path == "playwright.config.ts":
        return {"web", "web_dev"}
    if path.startswith(("tests/web/", "vitest")) or path == "eslint.config.mjs":
        return {"web"}

    scopes = {"bert"} if path in BERT_SHARED_PATHS or path.startswith(BERT_SHARED_PREFIXES) else set()
    if path.startswith("apps/fleetworks-desktop/"):
        return {"desktop", "local_backend"}
    if path.startswith("apps/web-desktop/__tests__/"):
        return {"web"}
    if path == "scripts/fleetworks_native_verify.py":
        return {"desktop"}
    if path in {
        ".github/workflows/fleetworks-native.yml",
        ".github/workflows/fleetworks-native-linux.yml",
        "scripts/fleetworks_candidate.py",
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
        "crates/argos-osint-core/src/storage/", "crates/fleetworks-vigil-runtime/", "crates/argos-osint-core/tests/storage_",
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
    )) or path in {
        ".github/workflows/mutation.yml",
        ".github/workflows/datasets.yml",
        ".github/workflows/commit-policy.yml",
        ".github/workflows/ui-visual-review.yml",
        ".github/scripts/ui_visual_review.py",
        ".gitignore",
        "release-please-config.json",
        ".release-please-manifest.json",
        "scripts/fleetworks_config_reset.py",
        "scripts/fleetworks_reset_local_data.py",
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


def affected_products(paths):
    """Parallel product selection keeps the format-2 scope vocabulary stable."""
    selected = set()
    for path in paths:
        if not path or path.endswith(".md"):
            continue
        if (path in SHARED_PRIMARY_PATHS or path.startswith(SUITE_SHARED)
                or path.startswith(("apps/fleetworks-desktop/resources/", "crates/fleetworks-contracts/",
                                    "crates/fleetworks-bbk-contracts/", "crates/fleetworks-migration/"))
                or path in {"scripts/fleetworks_candidate.py", "scripts/fleetworks_native_verify.py",
                            ".github/workflows/fleetworks-native-linux.yml"}
                or path_scopes(path) == ALL_SCOPES):
            return set(PRODUCT_PREFIXES)
        for product, prefixes in PRODUCT_PREFIXES.items():
            if path.startswith(prefixes):
                selected.add(product)
        if "desktop" in path_scopes(path):
            selected.add("venture")
    return selected


def git_paths(*args, cwd=None):
    raw = subprocess.check_output(["git", *args], stderr=subprocess.DEVNULL, cwd=cwd)
    return map(os.fsdecode, raw.split(b"\0"))


def valid_sha(value):
    return isinstance(value, str) and re.fullmatch(r"[0-9a-f]{40}", value) is not None and value != "0" * 40


def valid_sha256(value):
    return isinstance(value, str) and re.fullmatch(r"[0-9a-f]{64}", value) is not None


def _sha256_file(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def _safe_relative_posix(value):
    if not isinstance(value, str) or not value:
        return False
    relative = PurePosixPath(value)
    return not relative.is_absolute() and ".." not in relative.parts and value == relative.as_posix()


def _resolve_package_target(value):
    if not isinstance(value, str):
        return None
    if value in PACKAGE_TARGETS:
        return value
    return RUST_TO_PACKAGE_TARGET.get(value)


def _inspect_binary_architecture(path, expected_format, expected_machine):
    with path.open("rb") as source:
        header = source.read(24)
    if expected_format == "elf":
        if len(header) < 20 or header[:4] != b"\x7fELF":
            return False, "not an ELF binary"
        if header[4] != 2 or header[5] != 1:
            return False, "expected 64-bit little-endian ELF binary"
        machine = struct.unpack_from("<H", header, 18)[0]
        if machine != expected_machine:
            return False, f"ELF machine {machine} does not match expected {expected_machine}"
        return True, None
    if expected_format == "mach":
        if len(header) < 8:
            return False, "truncated Mach-O header"
        if header[:4] == b"\xcf\xfa\xed\xfe":
            cputype = struct.unpack_from("<I", header, 4)[0]
        elif header[:4] == b"\xfe\xed\xfa\xcf":
            cputype = struct.unpack_from(">I", header, 4)[0]
        else:
            return False, "not a 64-bit Mach-O binary"
        if cputype != expected_machine:
            return False, f"Mach-O cputype 0x{cputype:x} does not match expected 0x{expected_machine:x}"
        return True, None
    return False, f"unsupported binary format {expected_format}"


def _parse_mode(value):
    if isinstance(value, int) and not isinstance(value, bool):
        return value
    if isinstance(value, str):
        raw = value.strip().lower()
        if re.fullmatch(r"(?:0o)?[0-7]{3,4}", raw):
            return int(raw.removeprefix("0o"), 8)
    return None


def _validate_single_package(target_label, manifest, manifest_path, bundle_dir, required_models):
    spec = PACKAGE_TARGETS[target_label]
    errors = []
    if manifest.get("dirty") is not False:
        errors.append(f"{target_label}: package manifest must be clean (dirty=false)")
    platform_name = manifest.get("platform")
    if platform_name is not None and platform_name != spec["platform"]:
        errors.append(f"{target_label}: platform {platform_name!r} does not match {spec['platform']!r}")
    architecture = manifest.get("architecture")
    if architecture not in spec["architectures"]:
        errors.append(f"{target_label}: architecture {architecture!r} does not match {sorted(spec['architectures'])}")

    files = manifest.get("files")
    if not isinstance(files, dict) or not files:
        errors.append(f"{target_label}: files digest manifest must be a non-empty mapping")
        files = {}
    else:
        for rel_path, digest in files.items():
            if not _safe_relative_posix(rel_path):
                errors.append(f"{target_label}: unsafe manifest file path {rel_path!r}")
            if not valid_sha256(digest):
                errors.append(f"{target_label}: invalid SHA-256 digest for {rel_path!r}")

    # Validate archive digest manifest sidecar/field when declared.
    if "archive_sha256" in manifest and not valid_sha256(manifest["archive_sha256"]):
        errors.append(f"{target_label}: invalid archive_sha256 digest")
    digest_manifest = manifest.get("digest_manifest")
    if digest_manifest is not None:
        if not isinstance(digest_manifest, dict) or not valid_sha256(digest_manifest.get("sha256")):
            errors.append(f"{target_label}: digest_manifest requires a valid sha256")

    # Required desktop and companion executables.
    desktop_rel = spec["desktop"]
    companion_rel = spec["companion"]
    if desktop_rel not in files:
        errors.append(f"{target_label}: missing desktop executable {desktop_rel!r} in files manifest")
    companion = manifest.get("companion")
    if not isinstance(companion, dict):
        errors.append(f"{target_label}: missing companion metadata")
    else:
        if companion.get("relative_path") != companion_rel:
            errors.append(
                f"{target_label}: companion relative_path {companion.get('relative_path')!r} "
                f"does not match {companion_rel!r}"
            )
        if not valid_sha256(companion.get("sha256")):
            errors.append(f"{target_label}: companion sha256 is missing or invalid")
        elif files.get(companion_rel) != companion.get("sha256"):
            errors.append(f"{target_label}: companion sha256 does not match files[{companion_rel!r}]")
        comp_arch = companion.get("architecture")
        if comp_arch not in spec["architectures"]:
            errors.append(
                f"{target_label}: companion architecture {comp_arch!r} "
                f"does not match {sorted(spec['architectures'])}"
            )

    # Required model assets: Dense, Vigil, BBK, Assistant.
    model_assets = manifest.get("model_assets")
    if model_assets is not None and not isinstance(model_assets, dict):
        errors.append(f"{target_label}: model_assets must be a mapping")
        model_assets = {}
    model_assets = model_assets or {}
    inbox_pack = manifest.get("inbox_qa_pack")
    worker_rel = f"{spec['inbox_pack']}/{ASSISTANT_WORKER_REL}"
    model_digests = {}

    for model_name in required_models:
        entry = model_assets.get(model_name)
        if entry is None and model_name == "assistant" and isinstance(inbox_pack, dict):
            entry = inbox_pack
        if not isinstance(entry, dict):
            errors.append(f"{target_label}: missing required model asset {model_name!r}")
            continue
        digest = entry.get("sha256") or entry.get("manifest_sha256")
        if not valid_sha256(digest):
            errors.append(f"{target_label}: model asset {model_name!r} is missing a valid sha256")
        else:
            model_digests[model_name] = digest
        rel_path = entry.get("relative_path")
        if model_name == "assistant":
            pack_root = rel_path or spec["inbox_pack"]
            if pack_root != spec["inbox_pack"]:
                errors.append(
                    f"{target_label}: assistant pack path {pack_root!r} does not match {spec['inbox_pack']!r}"
                )
            # Always inspect the target-specific worker, even with bad metadata.
            pack_manifest_rel = f"{pack_root}/manifest.json"
            if pack_manifest_rel in files and valid_sha256(entry.get("manifest_sha256")):
                if files[pack_manifest_rel] != entry["manifest_sha256"]:
                    errors.append(f"{target_label}: assistant pack manifest_sha256 differs from files manifest")
            elif pack_manifest_rel not in files and rel_path not in files:
                errors.append(f"{target_label}: assistant pack manifest {pack_manifest_rel!r} missing from files")
            if worker_rel not in files:
                errors.append(f"{target_label}: assistant worker {worker_rel!r} missing from files manifest")
            worker_arch = entry.get("worker_architecture") or entry.get("architecture")
            if worker_arch is None and bundle_dir is None:
                errors.append(f"{target_label}: missing assistant worker architecture or bundle for inspection")
            elif worker_arch is not None and worker_arch not in spec["architectures"]:
                errors.append(
                    f"{target_label}: assistant worker architecture {worker_arch!r} "
                    f"does not match {sorted(spec['architectures'])}"
                )
            worker_target = entry.get("target")
            if worker_target is not None and _resolve_package_target(worker_target) != target_label:
                errors.append(f"{target_label}: assistant pack target {worker_target!r} does not match {target_label}")
        else:
            if not _safe_relative_posix(rel_path):
                errors.append(f"{target_label}: unsafe path for model asset {model_name!r}: {rel_path!r}")
            elif rel_path not in files:
                errors.append(f"{target_label}: model asset {model_name!r} path {rel_path!r} missing from files")
            elif valid_sha256(digest) and files[rel_path] != digest:
                errors.append(f"{target_label}: model asset {model_name!r} digest differs from files[{rel_path!r}]")

    # Executable permissions declared in manifest.
    required_execs = (desktop_rel, companion_rel, worker_rel)
    permissions = manifest.get("permissions")
    if isinstance(permissions, dict):
        for exec_rel in required_execs:
            mode = _parse_mode(permissions.get(exec_rel))
            if mode is None:
                errors.append(f"{target_label}: missing executable permission entry for {exec_rel!r}")
            elif not (mode & 0o111):
                errors.append(f"{target_label}: {exec_rel!r} is not executable (mode {oct(mode)})")
    elif "executable_files" in manifest:
        exec_list = manifest["executable_files"]
        if not isinstance(exec_list, list):
            errors.append(f"{target_label}: executable_files must be a list")
        else:
            exec_set = set(exec_list)
            for exec_rel in required_execs:
                if exec_rel not in exec_set:
                    errors.append(f"{target_label}: {exec_rel!r} is missing from executable_files")
    elif bundle_dir is None:
        errors.append(
            f"{target_label}: executable permissions cannot be verified without 'permissions', "
            f"'executable_files', or an on-disk bundle directory"
        )

    # Optional on-disk verification of bundle files, worker/binary architectures, and permissions.
    if bundle_dir is not None:
        bundle_root = Path(bundle_dir)
        if not bundle_root.is_dir() or bundle_root.is_symlink():
            errors.append(f"{target_label}: bundle directory {bundle_root} is missing or a symlink")
        else:
            resolved_root = bundle_root.resolve()
            for rel_path, expected_digest in files.items():
                if not _safe_relative_posix(rel_path):
                    continue
                disk_path = bundle_root.joinpath(*PurePosixPath(rel_path).parts)
                if disk_path.is_symlink() or not disk_path.is_file():
                    errors.append(f"{target_label}: bundle file {rel_path!r} is missing or a symlink")
                    continue
                if not disk_path.resolve().is_relative_to(resolved_root):
                    errors.append(f"{target_label}: bundle file {rel_path!r} escapes bundle root")
                    continue
                if _sha256_file(disk_path) != expected_digest:
                    errors.append(f"{target_label}: on-disk SHA-256 mismatch for {rel_path!r}")
            for exec_rel in required_execs:
                disk_path = bundle_root.joinpath(*PurePosixPath(exec_rel).parts)
                if not disk_path.is_file() or disk_path.is_symlink():
                    continue
                mode = stat.S_IMODE(disk_path.stat().st_mode)
                if not (mode & 0o111):
                    errors.append(f"{target_label}: on-disk {exec_rel!r} lacks execute permission ({oct(mode)})")
                arch_ok, reason = _inspect_binary_architecture(disk_path, spec["binary_format"], spec["machine"])
                if not arch_ok:
                    errors.append(f"{target_label}: on-disk {exec_rel!r} architecture mismatch: {reason}")

    return {
        "manifest": str(manifest_path),
        "revision": manifest.get("revision"),
        "rune_revision": manifest.get("rune_revision"),
        "version": manifest.get("version"),
        "architecture": architecture,
        "models": model_digests,
        "errors": errors,
    }


def validate_package_manifests(
    manifest_paths,
    *,
    expected_revision=None,
    bundle_dirs=None,
    required_models=REQUIRED_MODEL_ASSETS,
    strict=False,
):
    """Validate same-revision 3-target release manifests (linux-x86_64, macos-x86_64, macos-aarch64)."""
    errors = []
    if expected_revision is not None and not valid_sha(expected_revision):
        errors.append(f"Invalid expected_revision SHA: {expected_revision!r}")

    normalized_bundles = {}
    for raw_target, directory in (bundle_dirs or {}).items():
        canonical = _resolve_package_target(raw_target)
        if canonical is None:
            errors.append(f"Unknown bundle-dir target: {raw_target!r}")
        else:
            normalized_bundles[canonical] = Path(directory)

    loaded = {}
    for path_item in manifest_paths:
        path = Path(path_item)
        try:
            manifest = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, ValueError) as error:
            errors.append(f"Could not read manifest {path}: {error}")
            continue
        if not isinstance(manifest, dict):
            errors.append(f"Manifest {path} must be a JSON object")
            continue
        target_label = _resolve_package_target(manifest.get("target"))
        if target_label is None:
            errors.append(f"Manifest {path} has unsupported target {manifest.get('target')!r}")
            continue
        if target_label in loaded:
            errors.append(f"Duplicate manifest supplied for target {target_label}")
            continue
        loaded[target_label] = (path, manifest)

    missing_targets = sorted(set(PACKAGE_TARGETS) - set(loaded))
    for missing in missing_targets:
        errors.append(f"Missing required target manifest: {missing}")

    revisions = {}
    rune_revisions = {}
    versions = {}
    target_reports = {}
    for target_label in sorted(loaded):
        path, manifest = loaded[target_label]
        rev = manifest.get("revision")
        if not valid_sha(rev):
            errors.append(f"{target_label}: invalid Git revision {rev!r}")
        else:
            revisions[target_label] = rev
            if expected_revision is not None and rev != expected_revision:
                errors.append(f"{target_label}: revision {rev} does not match expected {expected_revision}")
        rune_rev = manifest.get("rune_revision")
        if not valid_sha(rune_rev):
            errors.append(f"{target_label}: invalid rune_revision {rune_rev!r}")
        else:
            rune_revisions[target_label] = rune_rev
        version = manifest.get("version")
        if not isinstance(version, str) or not version.strip():
            errors.append(f"{target_label}: missing release version")
        else:
            versions[target_label] = version
        report = _validate_single_package(
            target_label, manifest, path, normalized_bundles.get(target_label), required_models
        )
        target_reports[target_label] = report
        errors.extend(report["errors"])

    if len(set(revisions.values())) > 1:
        summary = ", ".join(f"{k}={v}" for k, v in sorted(revisions.items()))
        errors.append(f"Package manifests do not share one identical Git revision: {summary}")
    if len(set(rune_revisions.values())) > 1:
        summary = ", ".join(f"{k}={v}" for k, v in sorted(rune_revisions.items()))
        errors.append(f"Package manifests do not share one identical rune_revision: {summary}")
    if len(set(versions.values())) > 1:
        summary = ", ".join(f"{k}={v}" for k, v in sorted(versions.items()))
        errors.append(f"Package manifests do not share one identical version: {summary}")

    common_revision = next(iter(revisions.values())) if len(set(revisions.values())) == 1 else None
    result = {
        "ok": not errors,
        "revision": common_revision,
        "targets": target_reports,
        "errors": errors,
    }
    if strict and errors:
        raise ValueError("; ".join(errors))
    return result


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
    captures = commands.add_parser("product-captures", help="validate standalone Rune evidence")
    captures.add_argument("product", choices=fleetworks_native_verify.PRODUCT_SCENES)
    captures.add_argument("directory", type=Path)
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
    packages = commands.add_parser(
        "validate-packages",
        help="validate same-revision 3-target (linux-x86_64, macos-x86_64, macos-aarch64) package manifests",
    )
    packages.add_argument("--manifest", dest="manifests", action="append", type=Path, required=True,
                          help="path to a target package manifest JSON (supply all 3 targets)")
    packages.add_argument("--expected-revision", metavar="SHA", help="require every package to match this 40-char Git SHA")
    packages.add_argument("--bundle-dir", dest="bundle_dirs", action="append", default=[],
                          metavar="TARGET=PATH", help="optional unpacked bundle directory for on-disk digest/arch/perm checks")
    packages.add_argument("--json-output", type=Path, help="write the validation report JSON to this path")
    args = parser.parse_args()

    try:
        if args.command == "product-captures":
            fleetworks_native_verify.validate_product_captures(args.product, args.directory)
            return 0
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
        if args.command == "validate-packages":
            parsed_bundles = {}
            for entry in args.bundle_dirs:
                if "=" not in entry:
                    raise ValueError(f"Invalid --bundle-dir {entry!r}; expected TARGET=PATH")
                target_key, directory = entry.split("=", 1)
                parsed_bundles[target_key] = Path(directory)
            report = validate_package_manifests(
                args.manifests,
                expected_revision=args.expected_revision,
                bundle_dirs=parsed_bundles,
            )
            rendered = json.dumps(report, sort_keys=True, indent=2) + "\n"
            if args.json_output is not None:
                args.json_output.write_text(rendered, encoding="utf-8")
            print(rendered, end="", flush=True)
            return 0 if report["ok"] else 1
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
