#!/usr/bin/env python3
"""Inventory a verified format-2 bundle and optionally stage independent offline packs.

Run after verify-native. The supplied digest must identify the checked sidecar.
These unsigned pack candidates must be reviewed and signed before distribution.
"""

import argparse
import hashlib
import json
from pathlib import Path
import tempfile
import zipfile

import fleetworks_candidate as candidate
from fleetworks_platform import LINUX_NATIVE_TARGETS, NATIVE_TARGETS
from fleetworks_verify import valid_sha, valid_sha256


def owner(relative, target):
    linux = target in LINUX_NATIVE_TARGETS
    executable = "bin" if linux else "Contents/MacOS"
    resources = "share/fleetworks/resources" if linux else "Contents/Resources"
    if relative.startswith(f"{resources}/inbox-qa-pack/"):
        return "assistant"
    if (relative == f"{executable}/argos-api-host" or relative.startswith(f"{resources}/datasets/")
            or relative in {f"{resources}/{candidate.MODEL_RESOURCES[key]}" for key in ("dense", "vigil")}):
        return "embedded"
    if relative == candidate.embedded_manifest_path(target) or relative.startswith(f"{resources}/models/"):
        return "combined"
    return "venture"


def write_pack(bundle, files, name, destination):
    with zipfile.ZipFile(destination, "x", zipfile.ZIP_DEFLATED, compresslevel=6) as archive:
        for relative, row in files.items():
            if row["owner"] != name:
                continue
            info = zipfile.ZipInfo(relative)
            info.create_system = 3
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = (0o100755 if row["executable"] else 0o100644) << 16
            digest = hashlib.sha256()
            with (bundle / relative).open("rb") as source, archive.open(info, "w") as output:
                for block in iter(lambda: source.read(1024 * 1024), b""):
                    output.write(block)
                    digest.update(block)
            if digest.hexdigest() != row["sha256"]:
                raise ValueError("Pack source changed during staging")
    return {"file": destination.name, "bytes": destination.stat().st_size,
            "sha256": candidate.sha256(destination)}


def split(bundle, target, revision, manifest_sha256, output, *, archives=False):
    if (target not in NATIVE_TARGETS or not valid_sha(revision) or not valid_sha256(manifest_sha256)
            or output.exists() or bundle.is_symlink()):
        raise ValueError("Verified source identity and new destination required")
    relative_manifest = candidate.embedded_manifest_path(target)
    paths = {}
    for path in sorted(bundle.rglob("*")):
        if path.is_symlink() or not (path.is_dir() or path.is_file()):
            raise ValueError("Linked or special bundle member")
        if path.is_file():
            paths[path.relative_to(bundle).as_posix()] = path
    source = paths[relative_manifest].read_bytes()
    if hashlib.sha256(source).hexdigest() != manifest_sha256:
        raise ValueError("Unverified source manifest")
    manifest = json.loads(source)
    version = candidate.artifact_version(manifest["version"])
    if (manifest["format"] != candidate.NATIVE_FORMAT or manifest["target"] != target
            or manifest["revision"] != revision or not manifest.get("companion")
            or not manifest.get("inbox_qa_pack")):
        raise ValueError("A matching combined offline bundle is required")
    if set(paths) - {relative_manifest} != manifest["files"].keys():
        raise ValueError("Bundle inventory differs")
    files = {}
    sizes = dict.fromkeys(("venture", "assistant", "embedded", "combined"), 0)
    for relative, path in paths.items():
        digest = candidate.sha256(path)
        expected = manifest_sha256 if relative == relative_manifest else manifest["files"][relative]
        if digest != expected:
            raise ValueError("Pack member digest differs")
        group = owner(relative, target)
        sizes[group] += path.stat().st_size
        files[relative] = {"owner": group, "version": version, "bytes": path.stat().st_size,
                           "sha256": digest, "executable": bool(path.stat().st_mode & 0o111)}
    companion = files[manifest["companion"]["relative_path"]]
    if (companion["owner"] != "embedded" or not companion["executable"]
            or companion["sha256"] != manifest["companion"]["sha256"] or not sizes["assistant"]):
        raise ValueError("Incomplete offline resources")
    receipt = {"format": 1, "target": target, "revision": revision, "version": version,
               "source_manifest_sha256": manifest_sha256, "files": files, "bytes_by_owner": sizes,
               "archives": {}, "profile": manifest["profile"], "dirty": manifest["dirty"]}
    with tempfile.TemporaryDirectory(dir=output.parent) as temporary:
        stage = Path(temporary) / "packs"
        stage.mkdir()
        if archives:
            for name in ("embedded", "assistant"):
                path = stage / f"{name}-{version}-{target}.zip"
                receipt["archives"][name] = write_pack(bundle, files, name, path)
        (stage / "ownership.json").write_text(json.dumps(receipt, indent=2, sort_keys=True) + "\n")
        stage.rename(output)
    return receipt


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle", type=Path, required=True)
    parser.add_argument("--manifest-sha256", required=True)
    parser.add_argument("--target", choices=NATIVE_TARGETS, required=True)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--archives", action="store_true")
    split(**vars(parser.parse_args()))
