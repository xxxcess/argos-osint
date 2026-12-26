"""Prepare and verify exact-revision Nightly update targets without signing.

Supply independent receipt digest approvals from all three native hosts. The
macOS receipts must come from a protected signing and notarization review.
The unqualified ad hoc candidates emitted by ordinary CI cannot be promoted.
"""

import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import shutil
import stat
import tempfile
import zipfile

import fleetworks_candidate as candidate
import fleetworks_qa_pack as qa
from fleetworks_platform import DARWIN_NATIVE_TARGETS, NATIVE_TARGETS

PRODUCTS = ("venture", "bbk", "vigil")
RELEASES = "https://github.com/xxxcess/argos-osint/releases"
REVIEW = "nightly-update.json"
MAX_RECEIPT_BYTES = 1024 * 1024


def receipt_name(target):
    return f"nightly-update-{target}.json"


def release_tag(target, version):
    return f"venture-update-platform-{target}-v{version}"


def archive_name(product, target, version):
    return f"{product}-{version}-{target}.zip"


def json_bytes(value):
    return (json.dumps(value, sort_keys=True, indent=2) + "\n").encode()


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def checked_json(path):
    if path.is_symlink() or not path.is_file() or path.stat().st_size > MAX_RECEIPT_BYTES:
        raise ValueError(f"Missing or invalid {path.name}")
    data = path.read_bytes()
    return json.loads(data, object_pairs_hook=qa.unique_pairs), sha256(data)


def require_version(version, revision):
    if (not re.fullmatch("[a-f0-9]{40}", revision)
            or not re.fullmatch(rf"[0-9]+\.[0-9]+\.[0-9]+-nightly\.[1-9][0-9]*\.g{revision}", version)):
        raise ValueError("Expected an exact supported Nightly build identity")


def archive_members(archive, product, target):
    """Measure the archive and pin its actual entry point."""
    mac = target in DARWIN_NATIVE_TARGETS
    bundle = f"{candidate.PRODUCT_NAMES[product]}.app" if mac else ""
    prefix = f"{bundle}/Contents/MacOS" if mac else "bin"
    entry = f"{prefix}/{candidate.PRODUCT_BINARIES[product]}"
    executables = {entry}
    required = set()
    if product == "venture":
        pack = PurePosixPath(candidate._inbox_pack_path(target))
        if mac:
            pack = bundle / pack
        executables.update({f"{prefix}/{candidate.COMPANION_BINARY}", str(pack / qa.WORKER)})
        required.update(str(pack / name) for name in (qa.MANIFEST, *qa.GENERATOR_FILES[qa.DEFAULT_CHAT_MODEL]))
        required.update(str(pack.parent / name) for name in (
            "datasets/native-defaults.json", "datasets/argos_actors.csv",
            *(candidate.MODEL_RESOURCES[model] for model in candidate.COMPILED_MODELS),
        ))
    names = set()
    files = set()
    unpacked = 0
    entry_digest = None
    with zipfile.ZipFile(archive) as payload:
        items = payload.infolist()
        if not 1 <= len(items) <= 4096:
            raise ValueError("Invalid number of Nightly archive members")
        for item in items:
            raw = item.filename
            name = raw.rstrip("/")
            parts = name.split("/")
            mode = item.external_attr >> 16
            if (raw != item.orig_filename or len(raw) > 1024 or name in names
                    or any(p in ("", ".", "..") for p in parts) or "\\" in raw
                    or (mac and parts[0] != bundle)
                    or stat.S_IFMT(mode) != (stat.S_IFDIR if item.is_dir() else stat.S_IFREG)):
                raise ValueError("Invalid Nightly archive member")
            names.add(name)
            unpacked += item.file_size
            if unpacked > 2**32:
                raise ValueError("Nightly archive exceeds the expanded size limit")
            if item.is_dir():
                continue
            files.add(name)
            if name in executables and (not mode & stat.S_IXUSR or not item.file_size):
                raise ValueError("Invalid Nightly executable")
            if name == entry:
                with payload.open(item) as binary:
                    entry_digest = hashlib.file_digest(binary, "sha256").hexdigest()
    if not entry_digest or not (executables | required) <= files:
        raise ValueError("Nightly update is missing required application or Workstation files")
    return unpacked, entry_digest


def package_row(archive, product, target, version, revision):
    require_version(version, revision)
    if (target not in NATIVE_TARGETS or product not in PRODUCTS or archive.name != archive_name(product, target, version)
            or archive.is_symlink() or not archive.is_file() or not 0 < archive.stat().st_size <= 2**31):
        raise ValueError("Missing or invalid Nightly update archive")
    unpacked, executable = archive_members(archive, product, target)
    mac = target in DARWIN_NATIVE_TARGETS
    tag = release_tag(target, version)
    return {
        "product": product, "version": version, "revision": revision, "channel": "nightly",
        "os": "macos" if mac else "linux", "arch": target.split("-")[0], "format": "zip",
        "url": f"{RELEASES}/download/{tag}/{archive.name}", "notes": f"{RELEASES}/tag/{tag}",
        "signature": archive.name, "bytes": archive.stat().st_size, "sha256": candidate.sha256(archive),
        "executable_sha256": executable, "unpacked_bytes": unpacked, "staging_bytes": unpacked,
        "minimum_os": "14.0" if mac else "glibc 2.39", "launcher_min": "1.0.0", "launcher_max": "1.9.9",
        "protocol_min": 1, "protocol_max": 1, "schema": 1, "dependencies": [], "rollout": "active",
    }


def write_candidate(directory, bundle, companion_archives, target, version, revision):
    """Emit a separate candidate beside the unchanged bootstrap artifacts."""
    directory.mkdir()
    core = directory / archive_name("venture", target, version)
    # BBK and Vigil are already compressed. Store only these exact catalog
    # members verbatim, leaving executables and other resources compressed.
    companion_archives = tuple(companion_archives)
    candidate._zip_app(bundle, core, include_root=target in DARWIN_NATIVE_TARGETS, stored=companion_archives)
    for path in companion_archives:
        shutil.copyfile(path, directory / path.name)
    packages = [
        package_row(directory / archive_name(product, target, version), product, target, version, revision)
        for product in PRODUCTS
    ]
    receipt = {
        "format": 1, "profile": "nightly-update", "channel": "nightly", "target": target,
        "version": version, "revision": revision, "notarized_team": None, "packages": packages,
    }
    (directory / receipt_name(target)).write_bytes(json_bytes(receipt))


def verify_candidate(directory, target, version, revision, *, exact=False, approved_digest=None, team=None):
    require_version(version, revision)
    if target not in NATIVE_TARGETS or directory.is_symlink() or not directory.is_dir():
        raise ValueError("Missing Nightly update candidate")
    filename = receipt_name(target)
    receipt, digest = checked_json(directory / filename)
    if (receipt.keys() != {"format", "profile", "channel", "target", "version", "revision",
                          "notarized_team", "packages"}
            or receipt["format"] != 1 or receipt["profile"] != "nightly-update"
            or receipt["channel"] != "nightly" or receipt["target"] != target
            or receipt["version"] != version or receipt["revision"] != revision):
        raise ValueError("Nightly update receipt differs from the exact build")
    notarized = receipt["notarized_team"]
    if (approved_digest is not None and approved_digest != digest
            or notarized is not None and (target not in DARWIN_NATIVE_TARGETS
                or not isinstance(notarized, str) or not re.fullmatch("[A-Z0-9]{10}", notarized))
            or team is not None and target in DARWIN_NATIVE_TARGETS and notarized != team):
        raise ValueError("Nightly update is unapproved or lacks verified macOS notarization")
    names = [archive_name(product, target, version) for product in PRODUCTS]
    if exact and {path.name for path in directory.iterdir()} != set(names) | {filename}:
        raise ValueError("Unexpected Nightly candidate assets")
    packages = [
        package_row(directory / name, product, target, version, revision)
        for name, product in zip(names, PRODUCTS)
    ]
    if receipt["packages"] != packages:
        raise ValueError("Nightly update bytes differ from the native receipt")
    return packages, digest


def review_data(version, revision, team, approvals):
    require_version(version, revision)
    if (not isinstance(team, str) or not re.fullmatch("[A-Z0-9]{10}", team)
            or approvals.keys() != NATIVE_TARGETS.keys()
            or not all(isinstance(digest, str) and re.fullmatch("[0-9a-f]{64}", digest)
                       for digest in approvals.values())):
        raise ValueError("All three independently reviewed receipts and the Apple team are required")
    return {"format": 1, "channel": "nightly", "version": version, "revision": revision,
            "team": team, "receipts": approvals}


def approved_rows(directory, approved_digest):
    """Recheck the offline plan, native receipts and bytes before using the signer."""
    plan, digest = checked_json(directory / REVIEW)
    if digest != approved_digest:
        raise ValueError("Nightly update review does not match approval")
    if plan != review_data(plan["version"], plan["revision"], plan["team"], plan["receipts"]):
        raise ValueError("Invalid reviewed Nightly update plan")
    rows = []
    for target, receipt in sorted(plan["receipts"].items()):
        packages, _ = verify_candidate(directory, target, plan["version"], plan["revision"],
                                       approved_digest=receipt, team=plan["team"])
        rows.extend(packages)
    return rows


def prepare(output, folders, approvals, version, revision, team):
    """Create a pinned inventory for the existing offline TUF signer."""
    plan = review_data(version, revision, team, approvals)
    if output.exists() or output.is_symlink() or folders.keys() != approvals.keys():
        raise ValueError("Expected three platform folders and a fresh output directory")
    with tempfile.TemporaryDirectory(dir=output.parent) as folder:
        stage = Path(folder) / "updates"
        stage.mkdir()
        for target, directory in sorted(folders.items()):
            filename = receipt_name(target)
            packages, _ = verify_candidate(directory, target, version, revision, exact=True,
                                           approved_digest=approvals[target], team=team)
            for name in [filename, *(item["signature"] for item in packages)]:
                shutil.copyfile(directory / name, stage / name)
        data = json_bytes(plan)
        (stage / REVIEW).write_bytes(data)
        review_digest = sha256(data)
        inventory = json_bytes({"format": 3, "packages": approved_rows(stage, review_digest)})
        (stage / "products.json").write_bytes(inventory)
        stage.rename(output)
    return sha256(inventory), review_digest


def keyed(values, convert):
    result = {}
    for value in values:
        key, delim, payload = value.partition("=")
        if not delim or not payload or key in result:
            raise ValueError("Expected one target=value per platform")
        result[key] = convert(payload)
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--head", required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--team", required=True)
    parser.add_argument("--platform", required=True, action="append", metavar="TARGET=DIRECTORY")
    parser.add_argument("--approved-receipt", required=True, action="append", metavar="TARGET=SHA256")
    args = parser.parse_args()
    inventory, review = prepare(args.output, keyed(args.platform, Path), keyed(args.approved_receipt, str),
                                args.version, args.head, args.team)
    print(f"inventory_sha256={inventory}\nreview_sha256={review}")
