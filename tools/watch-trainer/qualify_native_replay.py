"""Replay synthetic Vigil observations against a verified native companion package."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from train import ROOT
from release_vigil import export_release_replay

sys.path.insert(0, str(ROOT.parents[1] / "scripts"))
import fleetworks_candidate as candidate


def checked_file(path, expected_digest):
    if path.resolve(strict=True) != path or not path.is_file():
        raise ValueError(f"Expected a regular package file at {path}")
    digest = candidate.sha256(path)
    if digest != expected_digest:
        raise ValueError(f"Package file digest differs for {path.name}")
    return digest


def qualify(bundle, target, manifest_sha256):
    bundle = bundle.resolve(strict=True)
    manifest_path = bundle / candidate.embedded_manifest_path(target)
    checked_file(manifest_path, manifest_sha256)
    manifest = json.loads(manifest_path.read_text())
    if manifest["format"] != candidate.NATIVE_FORMAT or manifest["target"] != target:
        raise ValueError("Unexpected native package format or target")
    linux = target in candidate.LINUX_NATIVE_TARGETS
    companion_relative = f"{'bin' if linux else 'Contents/MacOS'}/{candidate.COMPANION_BINARY}"
    resource_relative = (Path(candidate._inbox_pack_path(target)).parent
                         / candidate.MODEL_RESOURCES["vigil"]).as_posix()
    companion = manifest["companion"]
    model = manifest["model_assets"]["vigil"]
    for component, relative in ((companion, companion_relative), (model, resource_relative)):
        if component["relative_path"] != relative or manifest["files"][relative] != component["sha256"]:
            raise ValueError(f"Native manifest identity differs for {relative}")
    binary = bundle / companion_relative
    binary_digest = checked_file(binary, companion["sha256"])
    if not candidate.binary_architecture_matches(binary, target):
        raise ValueError("Native companion architecture differs from target")
    checkpoint_digest = checked_file(bundle / resource_relative, model["sha256"])

    with tempfile.TemporaryDirectory() as directory:
        replay = Path(directory) / "reference.jsonl"
        reference = export_release_replay(replay)
        if reference["checkpoint_sha256"] != checkpoint_digest:
            raise ValueError("Packaged Vigil checkpoint differs from the Python reference")
        replay_digest = candidate.sha256(replay)
        with replay.open("rb") as input_file:
            process = subprocess.run(
                [binary, "--role", "vigil-model-replay"],
                stdin=input_file, stdout=subprocess.PIPE, check=True, timeout=90,
                env={"PATH": os.defpath},
            )
    runtime = json.loads(process.stdout)
    expected = {
        "schema": "watch-native-replay-report-v1",
        "os": "linux" if linux else "macos",
        "arch": target.split("-", 1)[0],
        "checkpoint_sha256": checkpoint_digest,
        "legacy_sha256": reference["legacy_sha256"],
        "cases": reference["cases"],
        "absolute_logit_tolerance": 0.0001,
    }
    if any(runtime.get(key) != value for key, value in expected.items()):
        raise ValueError("Vigil runtime receipt differs from the packaged reference")
    if not 0 <= runtime["max_logit_difference"] < expected["absolute_logit_tolerance"]:
        raise ValueError("Vigil runtime logit difference exceeds the declared tolerance")
    return {
        "schema": "fleetworks-vigil-packaged-replay-v1",
        "target": target,
        "revision": manifest["revision"],
        "run_id": manifest.get("run_id"),
        "run_attempt": manifest.get("run_attempt"),
        "manifest_sha256": manifest_sha256,
        "companion_sha256": binary_digest,
        "reference_sha256": replay_digest,
        "runtime": runtime,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle", type=Path, required=True, help="Extracted and verified native bundle")
    parser.add_argument("--target", choices=candidate.NATIVE_TARGETS, required=True)
    parser.add_argument("--manifest-sha256", required=True, help="Manifest digest from the release receipt")
    args = parser.parse_args()
    try:
        report = qualify(args.bundle, args.target, args.manifest_sha256)
    except (KeyError, OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"Vigil replay failed: {error}\n")
    print(json.dumps(report, indent=2, sort_keys=True, allow_nan=False))


if __name__ == "__main__":
    main()
