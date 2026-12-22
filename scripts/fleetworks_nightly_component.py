"""Build a reusable, unsigned native binary for Venture Nightly.

The caller selects a trusted Actions artifact, verifies its transport digest and
supplies the original run identity. The receipt binds its bytes to the inputs
needed by the consuming checkout. Only the final packager assigns a version.
"""

import argparse
import json
import os
from pathlib import Path
import re
import stat
import tempfile

import fleetworks_candidate as candidate
import fleetworks_nightly_inputs as inputs
import fleetworks_products as products
from fleetworks_platform import NATIVE_TARGETS, detect, resolve_native_target
from fleetworks_qa_pack import unique_pairs
from fleetworks_verify import valid_sha, valid_sha256

PRODUCTS = ("bbk", "vigil", "embedded")


def _identity(product, target, revision, source, run_id, run_attempt):
    if (product not in PRODUCTS or target not in NATIVE_TARGETS
            or not valid_sha(revision) or not valid_sha(source)
            or not re.fullmatch("[1-9][0-9]{0,19}", str(run_id))
            or not re.fullmatch("[1-9][0-9]{0,5}", str(run_attempt))):
        raise ValueError("Invalid component identity")
    fingerprint = inputs.fingerprints(revision, target)[product]
    if not valid_sha256(fingerprint):
        raise ValueError("Invalid component fingerprint")
    return {
        "format": 1, "product": product, "target": target,
        "source_sha": source, "fingerprint": fingerprint,
        "run_id": str(run_id), "run_attempt": int(run_attempt),
    }


def _measure(binary):
    info = binary.lstat()
    if not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= candidate.MAX_NATIVE_UNPACKED_BYTES:
        raise ValueError("Expected a bounded regular component binary")
    return {"bytes": info.st_size, "sha256": candidate.sha256(binary)}


def verify(directory, product, target, revision, *, source, run_id, run_attempt):
    """Return data for staging. Never execute a downloaded artifact in place."""
    if (directory.is_symlink() or not directory.is_dir()
            or {item.name for item in directory.iterdir()} != {"binary", "component.json"}):
        raise ValueError("Unexpected component artifact contents")
    receipt = directory / "component.json"
    info = receipt.lstat()
    if not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= 4096:
        raise ValueError("Missing or malformed component receipt")
    record = json.loads(receipt.read_bytes(), object_pairs_hook=unique_pairs)
    expected = _identity(product, target, revision, source, run_id, run_attempt)
    binary = directory / "binary"
    if (not isinstance(record, dict)
            or any(type(record.get(field)) is not int for field in ("format", "run_attempt", "bytes"))
            or record != {**expected, **_measure(binary)}):
        raise ValueError("Component origin, build inputs or bytes differ from the expected artifact")
    return binary


def _compile(product, target):
    environment = os.environ.copy()
    for key in ("FLEETWORKS_BUNDLED_CATALOG", "FLEETWORKS_PACK_VERSION", "FLEETWORKS_PACK_REVISION",
                "FLEETWORKS_HEAD", "SOURCE", "GITHUB_SHA", "GITHUB_RUN_ID", "GITHUB_RUN_NUMBER",
                "GITHUB_RUN_ATTEMPT"):
        environment.pop(key, None)
    environment.update(FLEETWORKS_CHANNEL="nightly", CARGO_INCREMENTAL="0",
                       CARGO_PROFILE_RELEASE_DEBUG="0", CARGO_PROFILE_RELEASE_OPT_LEVEL="2")
    if product == "embedded":
        candidate.verify_engine_free()
        name = candidate.COMPANION_BINARY
        command = candidate.cargo_companion_command(target, "release", agent=True, implicit_host=True)
    else:
        name = products.PRODUCTS[product]
        listing = candidate._run(
            ["cargo", "tree", "--locked", "--edges", "normal", "--prefix", "none",
             "-p", name, "--target", target], environment=environment, timeout=300,
        )
        products.verify_dependencies(product, listing)
        command = candidate.cargo_native_command(target, "release", agent=True, implicit_host=True,
                                                 product=product)
    result = candidate._run_cargo(command, environment=environment, timeout=10800)
    return candidate.cargo_executable(result, name=name, package=name)


def build(output, product, target, revision):
    if output.exists() or output.is_symlink():
        raise ValueError("Expected a fresh component output directory")
    head, dirty = candidate.repository_identity(revision=revision)
    if dirty:
        raise ValueError("Components require a clean checkout")
    info = detect()
    candidate.validate_toolchain(info)
    if resolve_native_target(info) != target:
        raise ValueError("Requested component target differs from the native host")
    identity = _identity(product, target, head, head, os.environ["GITHUB_RUN_ID"],
                         os.environ["GITHUB_RUN_ATTEMPT"])
    executable = _compile(product, target)
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as temporary:
        stage = Path(temporary) / "component"
        stage.mkdir()
        binary = stage / "binary"
        candidate._stage_executable(executable, binary, target, strip=False)
        candidate.inspect_native_binary(binary, target)
        binary.chmod(0o644)
        receipt = {**identity, **_measure(binary)}
        (stage / "component.json").write_text(json.dumps(receipt, sort_keys=True) + "\n")
        stage.rename(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--product", required=True, choices=PRODUCTS)
    parser.add_argument("--target", required=True, choices=NATIVE_TARGETS)
    parser.add_argument("--head", required=True)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    build(args.output, args.product, args.target, args.head)
