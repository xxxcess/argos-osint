#!/usr/bin/env python3
"""Prepare signed product metadata offline, without publishing or changing a root.

Use Python 3.12 and scripts/requirements-products.txt on an isolated signer.
The approval digest covers the entire channel inventory including rollout.
For optional packs, first run with --channel, one --pack-dir per verified
fleetworks_packs.py --archives output and --write-pack-inventory packs.json.
Review that file and its release provenance independently. To authorize it,
supply the same pack directories and --approved-packs-digest when signing.
"""

import argparse
from datetime import datetime, timedelta, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import tempfile
import zipfile

import fleetworks_nightly_update as nightly
import fleetworks_packs as packs
import fleetworks_qa_pack as qa

from securesystemslib.signer import Signer
from tuf.api.metadata import MetaFile, Metadata, Snapshot, TargetFile, Targets, Timestamp

TRUST = Path(__file__).resolve().parents[1] / "crates/fleetworks-updater/trust"


def root_chain(bootstrap, rotations):
    root = Metadata.from_bytes(bootstrap)
    root.verify_delegate("root", root)
    yield root.signed.version, bootstrap
    for rotation in rotations:
        data = rotation.read_bytes()
        candidate = Metadata.from_bytes(data)
        if candidate.signed.version != root.signed.version + 1:
            raise ValueError("Root rotation must be consecutive")
        root.verify_delegate("root", candidate)
        candidate.verify_delegate("root", candidate)
        root = candidate
        yield root.signed.version, data
    if root.signed.is_expired():
        raise ValueError("Expired root")


def signed_role(root, role, keys):
    metadata = Metadata(role)
    for key_id in root.signed.roles[role.type].keyids:
        if not re.fullmatch("[0-9a-f]{64}", key_id) or key_id in root.signed.roles["root"].keyids:
            raise ValueError("Require independent role keys and SHA-256 identifiers")
        path = keys / (key_id + ".pem")
        if path.exists():
            info = path.lstat()
            if path.is_symlink() or not path.is_file() or info.st_uid != os.getuid() or info.st_mode & 0o077:
                raise ValueError("Role signing keys must be owner-only files")
            signer = Signer.from_priv_key_uri("file2:" + str(path.resolve()), root.signed.keys[key_id])
            metadata.sign(signer, append=True)
    root.verify_delegate(role.type, metadata)
    return metadata.to_bytes()


def release_version(channel, revision, version):
    return (re.fullmatch(r"[0-9a-f]{40}", revision)
            and re.fullmatch(r"\d+\.\d+\.\d+" + (
                "" if channel == "stable" else rf"-{channel}\.[1-9]\d*\.g{revision}"), version, re.ASCII))


def check_pack_zip(path, files, receipt, host):
    manifest = packs.candidate.embedded_manifest_path(receipt["target"])
    with zipfile.ZipFile(path) as archive:
        entries = archive.infolist()
        if (archive.comment or len(entries) != len(files) or entries[0].header_offset != 0
                or {e.filename for e in entries} != files.keys()):
            raise ValueError("Unexpected, duplicate or missing ZIP member")
        for entry in entries:
            row = files[entry.filename]
            mode = 0o100755 if row["executable"] else 0o100644
            if (entry.orig_filename != entry.filename or entry.create_system != 3
                    or entry.external_attr != mode << 16 or entry.file_size != row["bytes"]
                    or entry.compress_type != zipfile.ZIP_DEFLATED or entry.flag_bits or entry.extra):
                raise ValueError("Invalid pack ZIP member type, size or mode")
            with archive.open(entry) as stream:
                if hashlib.file_digest(stream, "sha256").hexdigest() != row["sha256"]:
                    raise ValueError("Changed pack member")
        if manifest in files:
            if files[manifest]["bytes"] > 256 * 1024:
                raise ValueError("Oversized native manifest")
            source = json.loads(archive.read(manifest), object_pairs_hook=qa.unique_pairs)
            expected = {name: row["sha256"] for name, row in receipt["files"].items() if name != manifest}
            if (source["format"] != packs.candidate.NATIVE_FORMAT or source["dirty"] is not False
                    or any(source[key] != receipt[key] for key in ("profile", "version", "target", "revision"))
                    or not source.get("companion") or not source.get("inbox_qa_pack")
                    or source["files"] != expected):
                raise ValueError("Combined release manifest differs from pack receipt")
            pack = packs.candidate._verified_inbox_pack_metadata(
                source, receipt["target"], {key: row["bytes"] for key, row in files.items()})
            if (source["companion"]["relative_path"] != host
                    or expected.get(host) != source["companion"]["sha256"]):
                raise ValueError("Combined companion differs from pack receipt")
            prefix = pack["relative_path"] + "/"
            inner = prefix + qa.MANIFEST
            worker = json.loads(archive.read(inner), object_pairs_hook=qa.unique_pairs)
            pins = {name.removeprefix(prefix): row["sha256"] for name, row in files.items()
                    if name not in {manifest, inner}}
            if (worker["protocol"] != 1 or worker["target"] != receipt["target"]
                    or worker["files"] != pins or worker["model_revision"] != qa.GENERATOR_REVISION):
                raise ValueError("Assistant worker manifest differs from pack receipt")


def pack_package(folder, receipt, product):
    target, version = receipt["target"], receipt["version"]
    name = f"{product}-{version}-{target}.zip"
    archive = receipt["archives"][product]
    path = folder / name
    if (archive["file"] != name or not re.fullmatch("[a-zA-Z0-9_.-]{1,200}", name)
            or path.is_symlink() or not path.is_file() or not 0 < path.stat().st_size <= 2**31):
        raise ValueError("Invalid pack archive")
    tuf_target = TargetFile.from_file(name, str(path), ["sha256"])
    if tuf_target.length != archive["bytes"] or tuf_target.hashes["sha256"] != archive["sha256"]:
        raise ValueError("Changed pack archive")
    files = {key: row for key, row in receipt["files"].items() if row["owner"] == product}
    linux = target in packs.LINUX_NATIVE_TARGETS
    host = ("bin" if linux else "Contents/MacOS") + "/argos-api-host"
    resources = "share/fleetworks/resources/" if linux else "Contents/Resources/"
    prefix = resources + "inbox-qa-pack/"
    manifest = packs.candidate.embedded_manifest_path(target)
    if product == "embedded":
        required = {host, resources + "datasets/argos_actors.csv", resources + "datasets/native-defaults.json"}
        models = {resources + packs.candidate.MODEL_RESOURCES[key] for key in ("dense", "vigil")}
        if not files.keys() <= required | models:
            raise ValueError("Unknown Embedded resource")
    else:
        required = {manifest, prefix + qa.MANIFEST, prefix + qa.WORKER}
        required.update(prefix + name for name in qa.GENERATOR_FILES["gpt2-small"])
    if (not required <= files.keys() or len(files) > 4096
            or len({key.casefold() for key in files}) != len(files)):
        raise ValueError("Incomplete or ambiguous pack inventory")
    for key, row in files.items():
        relative = key.removeprefix(prefix)
        executable = key == host or relative in qa.EXECUTABLES
        if (not re.fullmatch(r"[a-zA-Z0-9_.+/-]{1,1024}", key)
                or any(part in ("", ".", "..") or len(part) > 255 for part in key.split("/"))
                or (relative.startswith("model/") and key not in required)
                or row.keys() != {"owner", "bytes", "sha256", "executable", "version"}
                or row["version"] != version or row["executable"] is not executable
                or type(row["bytes"]) is not int or row["bytes"] <= 0 or not qa.is_digest(row["sha256"])):
            raise ValueError("Invalid pack member")
    size = sum(row["bytes"] for row in files.values())
    if size != receipt["bytes_by_owner"][product] or size > 2**32:
        raise ValueError("Invalid unpacked pack size")
    check_pack_zip(path, files, receipt, host)
    return {"product": product, "version": version, "revision": receipt["revision"], "target": target,
            "signature": name, "bytes": tuf_target.length, "sha256": archive["sha256"],
            "unpacked_bytes": size, "files": files}, tuf_target


def pack_targets(channel, folders):
    """Regenerate the review bytes from complete split receipts and their two ZIPs."""
    receipts = {}
    releases = set()
    for folder in folders:
        path = folder / "ownership.json"
        if (folder.is_symlink() or path.is_symlink() or not path.is_file() or path.stat().st_size > 8 * 2**20):
            raise ValueError("Missing or invalid pack receipt")
        receipt = json.loads(path.read_bytes(), object_pairs_hook=qa.unique_pairs)
        target = receipt["target"]
        packs.candidate.artifact_version(receipt["version"])
        if (target not in packs.NATIVE_TARGETS or target in receipts or receipt["format"] != 1
                or receipt["revision"] == "0" * 40
                or receipt["dirty"] is not False or receipt["profile"] != "release"
                or not release_version(channel, receipt["revision"], receipt["version"])
                or receipt["archives"].keys() != {"embedded", "assistant"}
                or not qa.is_digest(receipt["source_manifest_sha256"])
                or receipt["files"][packs.candidate.embedded_manifest_path(target)]["sha256"]
                != receipt["source_manifest_sha256"]
                or any(packs.owner(key, target) != row["owner"] for key, row in receipt["files"].items())):
            raise ValueError("Expected clean, matching combined release receipts")
        releases.add((receipt["version"], receipt["revision"]))
        receipts[target] = folder, receipt
    if receipts.keys() != packs.NATIVE_TARGETS.keys() or len(releases) != 1:
        raise ValueError("Missing or mixed pack platforms")
    items, targets = [], {}
    for target in sorted(receipts):
        for product in ("assistant", "embedded"):
            item, entry = pack_package(*receipts[target], product)
            items.append(item)
            targets[item["signature"]] = entry
    data = (json.dumps({"format": 1, "channel": channel, "packages": items},
                       indent=2, sort_keys=True) + "\n").encode()
    if len(data) > 8 * 2**20:
        raise ValueError("Pack inventory exceeds 8 MiB")
    targets["packs.json"] = TargetFile.from_data("packs.json", data, ["sha256"])
    return data, targets


def release_targets(channel, assets, approved_digest, *, approved_nightly_update_digest=None):
    data = (assets / "products.json").read_bytes()
    if len(data) > 1024 * 1024 or hashlib.sha256(data).hexdigest() != approved_digest:
        raise ValueError("Inventory does not match review approval")
    inventory = json.loads(data, object_pairs_hook=qa.unique_pairs)
    if inventory["format"] != 3 or not inventory["packages"]:
        raise ValueError("A complete format-3 inventory is required")
    managed = channel == "nightly" and any(
        (item.get("product") == "venture" and item.get("format") == "zip")
        or item.get("url", "").startswith(nightly.RELEASES + "/download/venture-update-platform-")
        for item in inventory["packages"]
    )
    if managed:
        if not qa.is_digest(approved_nightly_update_digest):
            raise ValueError("Approved Nightly update review digest is required")
        if inventory != {"format": 3, "packages": nightly.approved_rows(
                assets, approved_nightly_update_digest)}:
            raise ValueError("Inventory differs from the reviewed Nightly update candidates")
    elif approved_nightly_update_digest is not None:
        raise ValueError("Nightly update approval requires the managed Nightly inventory")
    result = {"products.json": TargetFile.from_data("products.json", data, ["sha256"])}
    groups = {}
    for item in inventory["packages"]:
        name = item["signature"]
        product = item["product"]
        version = item["version"]
        if (item["channel"] != channel or product not in ("venture", "bbk", "vigil")
                or not release_version(channel, item["revision"], version)
                or item["rollout"] not in ("active", "paused")):
            raise ValueError("Invalid channel, source or release version")
        group = groups.setdefault(product, set())
        group.add((version, item["revision"], item["os"], item["arch"], item["format"]))
        system = "apple-darwin" if item["os"] == "macos" else "unknown-linux-gnu"
        expected = f"{product}-{version}-{item['arch']}-{system}.{item['format']}"
        if name != expected or not re.fullmatch("[a-zA-Z0-9_.-]{1,200}", name) or name in result:
            raise ValueError("Invalid or duplicate package identity")
        archive = assets / name
        if archive.is_symlink() or not archive.is_file():
            raise ValueError("Missing package")
        target = TargetFile.from_file(name, str(archive), ["sha256"])
        if target.length != item["bytes"] or target.hashes["sha256"] != item["sha256"]:
            raise ValueError("Changed package bytes")
        result[name] = target
    for product, group in groups.items():
        version, revision, *_ = next(iter(group))
        mac, linux = ("dmg", ("deb", "run")) if product == "venture" and not managed else ("zip", ("zip",))
        if group != {(version, revision, "macos", arch, mac) for arch in ("x86_64", "aarch64")} | {
                (version, revision, "linux", "x86_64", ext) for ext in linux}:
            raise ValueError("Missing or mixed platform packages")
    return data, result


def retain_targets(root, previous, names, targets, channel, version):
    """Only a separately named, previously authenticated package can remain eligible."""
    if previous is None:
        if names:
            raise ValueError("Retained packages require signed prior targets")
        return
    metadata = Metadata.from_bytes(previous.read_bytes())
    root.verify_delegate("targets", metadata)
    if metadata.signed.version >= version:
        raise ValueError("Increase the metadata version")
    pattern = r"(bbk|vigil)-[0-9]+\.[0-9]+\.[0-9]+"
    if channel != "stable":
        pattern += rf"-{channel}\.[1-9][0-9]*\.g[0-9a-f]{{40}}"
    pattern += r"-(?:x86_64-unknown-linux-gnu|(?:x86_64|aarch64)-apple-darwin)\.zip"
    for name in names:
        old = metadata.signed.targets.get(name)
        if (not re.fullmatch(pattern, name) or old is None or set(old.hashes) != {"sha256"}
                or name in targets or old.length <= 0):
            raise ValueError("Invalid rollback target")
        targets[name] = old


def prepare(channel, assets, approved_digest, keys, version, output, rotations=(), trust=TRUST,
            previous=None, retain=(), *, pack_dirs=(), approved_packs_digest=None,
            approved_nightly_update_digest=None):
    if os.environ.get("GITHUB_ACTIONS") or channel not in {"stable", "dev", "nightly"}:
        raise ValueError("Use the offline channel signer outside GitHub Actions")
    if output.exists() or version < 1:
        raise ValueError("Use a fresh output directory and positive metadata version")
    roots = dict(root_chain((trust / f"{channel}.root.json").read_bytes(), rotations))
    root = Metadata.from_bytes(roots[max(roots)])
    inventory, targets = release_targets(channel, assets, approved_digest,
                                         approved_nightly_update_digest=approved_nightly_update_digest)
    inventories = {"products.json": inventory}
    if pack_dirs or approved_packs_digest is not None:
        if not pack_dirs or not qa.is_digest(approved_packs_digest):
            raise ValueError("Pack directories and independent review digest required together")
        data, additional = pack_targets(channel, pack_dirs)
        if hashlib.sha256(data).hexdigest() != approved_packs_digest:
            raise ValueError("Pack inventory does not match review approval")
        inventories["packs.json"] = data
        targets.update(additional)
    retain_targets(root, previous, retain, targets, channel, version)
    now = datetime.now(timezone.utc)
    target_data = signed_role(root, Targets(
        version=version, expires=now + timedelta(days=30), targets=targets), keys)
    snapshot = signed_role(root, Snapshot(
        version=version, expires=now + timedelta(days=7),
        meta={"targets.json": MetaFile.from_data(version, target_data, ["sha256"])}), keys)
    timestamp = signed_role(root, Timestamp(
        version=version, expires=now + timedelta(hours=24),
        snapshot_meta=MetaFile.from_data(version, snapshot, ["sha256"])), keys)
    with tempfile.TemporaryDirectory(dir=output.parent) as temp:
        stage = Path(temp) / channel
        metadata = stage / "metadata"
        metadata.mkdir(parents=True)
        for number, data in roots.items():
            (metadata / f"{number}.root.json").write_bytes(data)
        (metadata / "root.json").write_bytes(roots[max(roots)])
        for name, data in (("targets.json", target_data), ("snapshot.json", snapshot)):
            (metadata / f"{version}.{name}").write_bytes(data)
            (metadata / name).write_bytes(data)
        (metadata / "timestamp.json").write_bytes(timestamp)
        (stage / "targets").mkdir()
        for name, data in inventories.items():
            for prefix in ("", targets[name].hashes["sha256"] + "."):
                (stage / "targets" / (prefix + name)).write_bytes(data)
        stage.rename(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--channel", required=True, choices=("stable", "dev", "nightly"))
    parser.add_argument("--assets", type=Path)
    parser.add_argument("--approved-digest")
    parser.add_argument("--keys", type=Path)
    parser.add_argument("--version", type=int)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--rotation", action="append", default=[], type=Path)
    parser.add_argument("--previous-targets", type=Path)
    parser.add_argument("--retain", action="append", default=[], help="approved rollback package basename")
    parser.add_argument("--pack-dir", action="append", default=[], type=Path)
    parser.add_argument("--approved-packs-digest")
    parser.add_argument("--approved-nightly-update-digest")
    parser.add_argument("--write-pack-inventory", type=Path)
    args = parser.parse_args()
    signing = (args.assets, args.approved_digest, args.keys, args.version, args.output)
    if args.write_pack_inventory:
        if (any(value is not None for value in signing) or args.approved_packs_digest is not None
                or args.approved_nightly_update_digest is not None
                or args.rotation or args.previous_targets or args.retain):
            parser.error("Review mode does not accept signing options")
        data, _ = pack_targets(args.channel, args.pack_dir)
        with args.write_pack_inventory.open("xb") as output:
            output.write(data)
        print(hashlib.sha256(data).hexdigest())
        raise SystemExit(0)
    if None in signing:
        parser.error("Signing requires --assets --approved-digest --keys --version --output")
    prepare(args.channel, args.assets, args.approved_digest, args.keys, args.version, args.output, args.rotation,
            previous=args.previous_targets, retain=args.retain, pack_dirs=args.pack_dir,
            approved_packs_digest=args.approved_packs_digest,
            approved_nightly_update_digest=args.approved_nightly_update_digest)
