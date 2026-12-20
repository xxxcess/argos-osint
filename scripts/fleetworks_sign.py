#!/usr/bin/env python3
"""Prepare signed product metadata offline, without publishing or changing a root.

Use Python 3.12 and scripts/requirements-products.txt on an isolated signer.
The approval digest covers the entire channel inventory including rollout.
"""

import argparse
from datetime import datetime, timedelta, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import tempfile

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


def release_targets(channel, assets, approved_digest):
    data = (assets / "products.json").read_bytes()
    if len(data) > 1024 * 1024 or hashlib.sha256(data).hexdigest() != approved_digest:
        raise ValueError("Inventory does not match review approval")
    inventory = json.loads(data)
    if inventory["format"] != 3 or not inventory["packages"]:
        raise ValueError("A complete format-3 inventory is required")
    result = {"products.json": TargetFile.from_data("products.json", data, ["sha256"])}
    groups = {}
    for item in inventory["packages"]:
        name = item["signature"]
        product = item["product"]
        version = item["version"]
        if (item["channel"] != channel or product not in ("venture", "bbk", "vigil")
                or not re.fullmatch(r"[0-9a-f]{40}", item["revision"])
                or not re.fullmatch(r"\d+\.\d+\.\d+" + (
                    "" if channel == "stable" else rf"-{channel}\.[1-9]\d*\.g{item['revision']}"), version, re.ASCII)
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
        mac, linux = ("dmg", ("deb", "run")) if product == "venture" else ("zip", ("zip",))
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
            previous=None, retain=()):
    if os.environ.get("GITHUB_ACTIONS") or channel not in {"stable", "dev", "nightly"}:
        raise ValueError("Use the offline channel signer outside GitHub Actions")
    if output.exists() or version < 1:
        raise ValueError("Use a fresh output directory and positive metadata version")
    roots = dict(root_chain((trust / f"{channel}.root.json").read_bytes(), rotations))
    root = Metadata.from_bytes(roots[max(roots)])
    inventory, targets = release_targets(channel, assets, approved_digest)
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
        for prefix in ("", approved_digest + "."):
            (stage / "targets" / (prefix + "products.json")).write_bytes(inventory)
        stage.rename(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--channel", required=True, choices=("stable", "dev", "nightly"))
    parser.add_argument("--assets", required=True, type=Path)
    parser.add_argument("--approved-digest", required=True)
    parser.add_argument("--keys", required=True, type=Path)
    parser.add_argument("--version", required=True, type=int)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--rotation", action="append", default=[], type=Path)
    parser.add_argument("--previous-targets", type=Path)
    parser.add_argument("--retain", action="append", default=[], help="approved rollback package basename")
    args = parser.parse_args()
    prepare(args.channel, args.assets, args.approved_digest, args.keys, args.version, args.output, args.rotation,
            previous=args.previous_targets, retain=args.retain)
