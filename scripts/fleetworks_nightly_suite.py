#!/usr/bin/env python3
"""Build an exact-revision, self-contained Venture Nightly on the native host.

The macOS apps are ad hoc signed only. No Developer ID, notarization, production
signing keys or stable promotion are involved. This command never publishes.
"""

import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile

import fleetworks_nightly_component as component
import fleetworks_nightly_plan as planner
import fleetworks_candidate as candidate
import fleetworks_linux_installer as installer
import fleetworks_nightly_update as update
import fleetworks_nightly_versions as versions
import fleetworks_products as products
from fleetworks_platform import DARWIN_NATIVE_TARGETS, NATIVE_TARGETS, detect, resolve_native_target
from fleetworks_verify import valid_sha

APPS = ("bbk", "vigil")
MAC_WARNING = ("Venture Nightly is a testing build. The apps are ad hoc signed, without "
               "Developer ID or Apple notarization. macOS may block opening them. "
               "Do not disable system security settings.\n")


def require_nightly(version, revision):
    candidate.artifact_version(version)
    if not valid_sha(revision) or not re.fullmatch(
            rf"[0-9]+\.[0-9]+\.[0-9]+-nightly\.[1-9][0-9]*\.g{revision}", version):
        raise ValueError("Expected X.Y.Z-nightly.N.g<full checkout SHA>")


def planned_inputs(target, revision, parts):
    if "VENTURE_PLAN" not in os.environ:
        return {}, None
    plan = json.loads(os.environ["VENTURE_PLAN"], object_pairs_hook=candidate.qa_pack.unique_pairs)
    expected = {"source": revision, "run_id": os.environ["GITHUB_RUN_ID"],
                "run_attempt": int(os.environ["GITHUB_RUN_ATTEMPT"])}
    if (plan["format"] != 1 or plan["target"] != target or plan["producer"] != expected
            or plan["products"] != list(planner.PRODUCTS)
            or plan["keys"] != planner.fingerprints(revision, target)):
        raise ValueError("Unexpected Venture input plan")
    inputs = Path(os.environ["RUNNER_TEMP"]) / "inputs"
    if inputs.is_symlink() or {f.name for f in inputs.iterdir()} != set(component.PRODUCTS):
        raise ValueError("Unexpected Venture component set")
    for part in planner.PARTS:
        producer = plan["sources"][part]
        same_run = (producer["source"] == revision and producer["run_id"] == expected["run_id"]
                    and 1 <= producer["run_attempt"] <= expected["run_attempt"])
        if (part in plan["builds"]) != same_run:
            raise ValueError("Unexpected Venture producer")
    binaries = {part: component.verify(inputs / part, part, target, revision, **plan["sources"][part])
                for part in parts}
    return binaries, plan["sources"]["assistant"]


def compile_product(product, target, version, revision, catalog=None):
    env = os.environ.copy()
    env.pop("FLEETWORKS_BUNDLED_CATALOG", None)
    env.update(FLEETWORKS_CHANNEL="nightly", FLEETWORKS_PACK_VERSION=version,
               FLEETWORKS_PACK_REVISION=revision)
    if product in ("venture", "nightly_verify"):
        env["FLEETWORKS_BUNDLED_CATALOG"] = str(catalog.resolve(strict=True))
    if product == "nightly_verify":
        command = [sys.executable, str(candidate.ROOT / "scripts/agent_cargo.py"), "build", "--locked",
                   "--release", "-p", "fleetworks-updater", "--example", product,
                   "--message-format=json-render-diagnostics"]
        result = candidate._run_cargo(command, environment=env, timeout=10800)
        return candidate.cargo_executable(result, name=product, package="fleetworks-updater", kind="example")
    name = products.PRODUCTS[product]
    listing = subprocess.check_output(["cargo", "tree", "--locked", "--edges", "normal", "--prefix", "none",
                                       "-p", name, "--target", target], text=True, cwd=candidate.ROOT, env=env)
    products.verify_dependencies(product, listing)
    command = candidate.cargo_native_command(target, "release", agent=True, implicit_host=True, product=product)
    result = candidate._run_cargo(command, environment=env, timeout=10800)
    return candidate.cargo_executable(result, name=name, package=name)


def sign_nightly(bundle):
    subprocess.run(["codesign", "--force", "--sign", "-", "--timestamp=none", bundle], check=True)
    subprocess.run(["codesign", "--verify", "--strict", bundle], check=True)


def stage_product(work, product, target, version, revision, catalog=None, *, binary=None):
    if binary is None:
        binary = compile_product(product, target, version, revision, catalog)
    bundle = work / candidate.native_bundle_name(target, product=product)
    executable = products.stage(bundle, binary, product, target, version, release=True)
    libraries = candidate.inspect_native_binary(executable, target)
    return bundle, executable, libraries


def optional_package(work, product, target, version, revision, *, binary=None, metadata=None):
    mac = target in DARWIN_NATIVE_TARGETS
    bundle, executable, libraries = stage_product(work, product, target, version, revision, binary=binary)
    if metadata is not None:
        versions.embed(bundle, target, metadata, (product,))
    if mac:
        sign_nightly(bundle)
    subprocess.run([executable, "--health-check"], check=True, timeout=20)
    archive = work / f"{product}-{version}-{target}.zip"
    candidate._zip_app(bundle, archive, include_root=mac)
    with zipfile.ZipFile(archive) as payload:
        if payload.testzip() is not None:
            raise ValueError("Damaged application ZIP")
        unpacked = sum(item.file_size for item in payload.infolist())
    release = "https://github.com/xxxcess/argos-osint/releases"
    return {
        "product": product, "version": version, "revision": revision, "channel": "nightly",
        "os": "macos" if mac else "linux", "arch": target.split("-")[0], "format": "zip",
        "url": f"{release}/download/v{version}/{archive.name}", "notes": f"{release}/tag/v{version}",
        "signature": archive.name, "bytes": archive.stat().st_size, "sha256": candidate.sha256(archive),
        "executable_sha256": candidate.sha256(executable), "unpacked_bytes": unpacked,
        "staging_bytes": unpacked, "minimum_os": "14.0" if mac else "glibc 2.39",
        "launcher_min": "1.0.0", "launcher_max": "1.9.9", "protocol_min": 1, "protocol_max": 1,
        "schema": 1, "dependencies": [], "rollout": "active",
    }, libraries


def verify_companions(bundle, target, version, revision, catalog):
    """Exercise the compiled-in updater against the exact ZIPs before outer signing."""
    binary = compile_product("nightly_verify", target, version, revision, catalog)
    mac = target in DARWIN_NATIVE_TARGETS
    probe = bundle / ("Contents/MacOS" if mac else "bin") / "nightly_verify"
    shutil.copyfile(binary, probe)
    probe.chmod(0o755)
    try:
        if mac:
            sign_nightly(probe)
        subprocess.run([probe], check=True, timeout=300)
    finally:
        probe.unlink()


def disk_image(bundle, image, work):
    disk = work / "image"
    disk.mkdir()
    bundle.rename(disk / bundle.name)
    (disk / "Applications").symlink_to("/Applications")
    (disk / "Read me.txt").write_text(MAC_WARNING + "\nDrag Venture to Applications to install it.\n")
    products.create_dmg(disk, image, "Venture Nightly")
    subprocess.run(["hdiutil", "verify", image], check=True)
    mount = work / "mounted"
    mount.mkdir()
    subprocess.run(["hdiutil", "attach", "-readonly", "-nobrowse", "-mountpoint", mount, image], check=True)
    return mount


def verify_installed(bundle, receipt):
    mac = receipt["target"] in DARWIN_NATIVE_TARGETS
    actual = products.inventory(bundle, "venture", receipt["version"])
    if actual != receipt["files"]:
        raise ValueError("Installed Nightly payload differs from staging")
    if mac:
        subprocess.run(["codesign", "--verify", "--strict", bundle], check=True)
    candidate._validate_extracted_inbox_pack(bundle, receipt["inbox_qa_pack"], receipt["target"])
    exe = bundle / ("Contents/MacOS" if mac else "bin") / candidate.NATIVE_BINARY
    subprocess.run([exe, "--version"], check=True, timeout=30)
    if os.environ.get("VENTURE_MODEL_REPLAY"):
        verify_installed_models(bundle, receipt)


def verify_installed_models(bundle, receipt):
    """Run offline checks against the mounted DMG or unpacked Linux installer."""
    target = receipt["target"]
    resources = Path(candidate._inbox_pack_path(target)).parent
    for model, source in candidate.COMPILED_MODELS.items():
        if candidate.sha256(bundle / resources / candidate.MODEL_RESOURCES[model]) != candidate.sha256(source):
            raise ValueError(f"Unexpected installed {model} model")
    manifest_digest = receipt["files"][candidate.embedded_manifest_path(target)]["sha256"]
    command = [sys.executable, "-B", str(candidate.ROOT / "tools/watch-trainer/qualify_native_replay.py"),
               "--bundle", str(bundle), "--target", target, "--manifest-sha256", manifest_digest]
    report = json.loads(subprocess.check_output(command, timeout=180))
    if report["revision"] != receipt["revision"] or report["runtime"]["debug_assertions"]:
        raise ValueError("Vigil replay requires the packaged release revision")
    print("Installed model verification", json.dumps(report, sort_keys=True), flush=True)


def stage_workstation(bundle, target, revision, pack_dir):
    """Use the same sibling discovery and resource paths as the combined app."""
    mac = target in DARWIN_NATIVE_TARGETS
    archive = pack_dir / f"Fleetworks-Inbox-QA-Pack-{target}.tar.gz"
    inputs, pack_source = planned_inputs(target, revision, ("embedded",))
    binary = inputs.get("embedded")
    expected = pack_source["source"] if pack_source else revision
    receipt = candidate._inbox_pack_receipt(archive, pack_dir / "digests.json", target, expected)
    if pack_source and (receipt.get("run_id") != pack_source["run_id"]
                        or receipt.get("run_attempt") != pack_source["run_attempt"]):
        raise ValueError("Assistant artifact is from a different run or attempt")
    if binary is None:
        command = candidate.cargo_companion_command(target, "release", agent=True, implicit_host=True)
        result = candidate._run_cargo(command, environment=os.environ.copy(), timeout=10800)
        binary = candidate.cargo_executable(result, name=candidate.COMPANION_BINARY,
                                            package=candidate.COMPANION_PACKAGE)
    host = bundle / ("Contents/MacOS" if mac else "bin") / candidate.COMPANION_BINARY
    candidate._stage_executable(binary, host, target)
    if mac:
        sign_nightly(host)
    libraries = candidate.inspect_native_binary(host, target)
    resources = bundle / ("Contents/Resources" if mac else "share/fleetworks/resources")
    resources.mkdir(parents=True, exist_ok=True)
    candidate._bundle_default_datasets(resources, candidate._read_dataset_pins())
    for model, source in candidate.COMPILED_MODELS.items():
        destination = resources / candidate.MODEL_RESOURCES[model]
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, destination)
        destination.chmod(0o644)
    pack = candidate._bundle_inbox_pack(bundle, archive, receipt, target)
    return libraries, pack


def write_workstation_manifest(bundle, target, version, revision, pack, libraries):
    """Pin the companion and its resources in the runtime's native manifest."""
    mac = target in DARWIN_NATIVE_TARGETS
    host = ("Contents/MacOS/" if mac else "bin/") + candidate.COMPANION_BINARY
    resources = Path(candidate._inbox_pack_path(target)).parent.as_posix() + "/"
    staged = products.inventory(bundle, "venture", version)
    # The complete installer receipt is generated after outer signing. The
    # runtime manifest pins only files that are final at this point.
    files = {name: row["sha256"] for name, row in staged.items()
             if name == host or name.startswith(resources)}
    models = {model: resources + candidate.MODEL_RESOURCES[model] for model in candidate.COMPILED_MODELS}
    manifest = {
        "format": candidate.NATIVE_FORMAT, "platform": "macos" if mac else "linux",
        "profile": "release", "channel": "nightly", "dirty": False,
        "target": target, "architecture": NATIVE_TARGETS[target], "version": version, "revision": revision,
        "bundle_identifier": products.BUNDLE_IDS["venture"],
        "companion": {"name": candidate.COMPANION_BINARY, "relative_path": host,
                      "architecture": NATIVE_TARGETS[target], "libraries": libraries, "sha256": files[host]},
        "default_datasets": candidate._read_dataset_pins(),
        "model_assets": {model: {"relative_path": name, "sha256": files[name]} for model, name in models.items()},
        "inbox_qa_pack": pack, "files": files,
    }
    candidate._verified_inbox_pack_metadata(manifest, target, {name: row["bytes"] for name, row in staged.items()})
    destination = bundle / candidate.embedded_manifest_path(target)
    candidate._write_json(destination, manifest)
    destination.chmod(0o644)


def package(output, target, version, revision, *, pack_dir=None, update_candidates=None):
    require_nightly(version, revision)
    if target not in NATIVE_TARGETS or output.exists() or output.is_symlink():
        raise ValueError("Expected a supported target and a fresh output directory")
    if pack_dir is None:
        raise ValueError("A verified Assistant artifact is required")
    if update_candidates is not None:
        configured = update_candidates.resolve()
        bootstrap = output.resolve()
        if (update_candidates.exists() or update_candidates.is_symlink() or configured == bootstrap
                or bootstrap in configured.parents or configured in bootstrap.parents):
            raise ValueError("Expected a separate fresh update output directory")
    mac = target in DARWIN_NATIVE_TARGETS
    if mac:
        print(MAC_WARNING, flush=True)
    output.parent.mkdir(parents=True, exist_ok=True)
    with ExitStack() as temporary:
        work = Path(temporary.enter_context(tempfile.TemporaryDirectory(dir=output.parent))).resolve()
        staged = work / "artifacts"
        staged.mkdir()
        binaries, _ = planned_inputs(target, revision, APPS)
        plan = json.loads(os.environ["VENTURE_PLAN"]) if "VENTURE_PLAN" in os.environ else None
        metadata = versions.manifest(target, version, revision, plan=plan)
        manifest_path = staged / "versions.json"
        manifest_path.write_bytes(versions.encode(metadata))
        items, libraries = [], {}
        for product in APPS:
            item, libraries[product] = optional_package(
                work, product, target, version, revision, binary=binaries.get(product), metadata=metadata)
            items.append(item)
        catalog = work / "products.json"
        catalog.write_text(json.dumps({"format": 3, "packages": items}, sort_keys=True) + "\n")
        bundle, _, libraries["venture"] = stage_product(work, "venture", target, version, revision, catalog)
        catalog_location = "Contents/Resources/catalog" if mac else "share/fleetworks/catalog"
        location = bundle / catalog_location
        location.mkdir(parents=True)
        for item in items:
            destination = location / item["signature"]
            (work / destination.name).rename(destination)
            destination.chmod(0o644)
            if candidate.sha256(destination) != item["sha256"]:
                raise ValueError("Bundled ZIP changed after compiling the catalog")
        verify_companions(bundle, target, version, revision, catalog)
        libraries["embedded"], pack = stage_workstation(bundle, target, revision, pack_dir)
        versions.embed(bundle, target, metadata, ("venture", "workstation"))
        write_workstation_manifest(bundle, target, version, revision, pack, libraries["embedded"])
        if mac:
            sign_nightly(bundle)
        package = staged / f"Venture-{version}-{target}.{'dmg' if mac else 'run'}"
        receipt = {
            "format": 1, "profile": "nightly-suite", "product": "venture", "version": version,
            "revision": revision, "target": target, "channel": "nightly", "libraries": libraries,
            "catalog_sha256": candidate.sha256(catalog), "bundled": items, "notarized_team": None,
            "versions_sha256": candidate.sha256(manifest_path),
            "warning": MAC_WARNING.strip() if mac else "Unsigned Nightly testing build.",
            "inbox_qa_pack": pack, "files": products.inventory(bundle, "venture", version),
        }
        if mac:
            mount = disk_image(bundle, package, work)
            try:
                verify_installed(mount / bundle.name, receipt)
            finally:
                subprocess.run(["hdiutil", "detach", mount], check=True)
            bundle = work / "image" / bundle.name
        else:
            products.linux_run(bundle, package, receipt)
            with zipfile.ZipFile(package) as archive:
                installed = work / "installed"
                installed.mkdir()
                installer.unpack(archive, installed)
            verify_installed(installed, receipt)
        receipt["packages"] = {package.name: {"sha256": candidate.sha256(package), "bytes": package.stat().st_size}}
        (staged / f"nightly-{target}.json").write_text(json.dumps(receipt, sort_keys=True, indent=2) + "\n")
        staged.rename(output)
        if update_candidates is not None:
            update_candidates.parent.mkdir(parents=True, exist_ok=True)
            update_stage = Path(temporary.enter_context(
                tempfile.TemporaryDirectory(dir=update_candidates.parent))) / "updates"
            update.write_candidate(
                update_stage, bundle,
                [bundle / catalog_location / item["signature"] for item in items],
                target, version, revision,
            )
            update_stage.rename(update_candidates)
    return receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--head", required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--pack-dir", required=True, type=Path)
    parser.add_argument("--update-candidates", type=Path, metavar="DIRECTORY")
    args = parser.parse_args()
    revision, dirty = candidate.repository_identity(revision=args.head)
    if dirty:
        parser.error("Nightly packaging requires a clean checkout")
    info = detect()
    candidate.validate_toolchain(info)
    package(args.output, resolve_native_target(info), args.version, revision, pack_dir=args.pack_dir,
            update_candidates=args.update_candidates)


if __name__ == "__main__":
    main()
