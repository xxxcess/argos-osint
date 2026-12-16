#!/usr/bin/env python3
"""Verify BBK-3 with a pinned native bundle and a same-revision MoE pack.

Runs a real Embedded companion with CPU PyTorch over private IPC. All pack
changes and workstation state are confined to a disposable directory. The
input digests must come from trusted artifact receipts.
"""

import argparse
from contextlib import contextmanager
from dataclasses import dataclass
import hashlib
import json
import os
import platform
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

from fleetworks_candidate import binary_architecture_matches, embedded_manifest_path, sha256
from fleetworks_local_backend_smoke import LocalIpcSession
from fleetworks_platform import NATIVE_TARGETS


CHECKPOINT = "fleetworks-moe.pt"
PACK_FILES = (CHECKPOINT, "imitated.pt", "runner.py", "features.py", "decision_head.py", "manifest.json")
MAX_PACK_FILE_BYTES = 4 * 1024 * 1024
MOE_CAPABILITY = "bbk.autopilot.moe"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha256_bytes(data):
    return hashlib.sha256(data).hexdigest()


def json_bytes(data):
    return json.dumps(data, sort_keys=True, separators=(",", ":"), allow_nan=False).encode("utf-8")


def regular_file(root, relative):
    path = root
    for component in Path(relative).parts:
        path = path / component
        require(not path.is_symlink(), f"Artifact path contains a symlink: {relative}")
    require(path.is_file(), f"Missing regular artifact file: {relative}")
    return path


def read_small(path):
    with path.open("rb") as source:
        data = source.read(MAX_PACK_FILE_BYTES + 1)
    require(0 < len(data) <= MAX_PACK_FILE_BYTES, f"Artifact size out of bounds: {path.name}")
    return data


def verify_companion(app, revision, manifest_sha256):
    app = app.resolve(strict=True)
    candidates = [embedded_manifest_path("x86_64-unknown-linux-gnu"),
                  embedded_manifest_path("aarch64-apple-darwin")]
    manifests = [relative for relative in candidates if (app / relative).is_file()]
    require(len(manifests) == 1, "Expected one embedded native manifest in the app bundle")
    data = read_small(regular_file(app, manifests[0]))
    require(sha256_bytes(data) == manifest_sha256, "Native manifest SHA-256 mismatch")
    manifest = json.loads(data)
    target = manifest["target"]
    require(target in NATIVE_TARGETS and embedded_manifest_path(target) == manifests[0],
            "Native manifest target does not match its bundle layout")
    require(manifest["revision"] == revision and manifest.get("dirty") is False,
            "Native manifest does not identify the requested clean revision")
    retained = manifest.get("dependency_provenance", {}).get("embedded_bundle")
    require(retained is None or retained["revision"] == revision,
            "Bundled companion was retained from a different revision")
    companion = manifest["companion"]
    expected_path = ("Contents/MacOS/argos-api-host" if target.endswith("-apple-darwin")
                     else "bin/argos-api-host")
    require(companion["relative_path"] == expected_path, "Unexpected companion executable path")
    binary = regular_file(app, expected_path)
    require(os.access(binary, os.X_OK), "Bundled companion is not executable")
    digest = sha256(binary)
    require(companion["sha256"] == digest, "Companion SHA-256 mismatch")
    require(binary_architecture_matches(binary, target), "Companion architecture does not match the manifest")
    return binary, digest, target


def verified_pack(root, revision, sums_sha256):
    root = root.resolve(strict=True)
    sums = read_small(regular_file(root, "SHA256SUMS"))
    require(sha256_bytes(sums) == sums_sha256, "Model pack SHA256SUMS digest mismatch")
    pins = {}
    for line in sums.decode("utf-8").splitlines():
        entry = re.fullmatch(r"([0-9a-f]{64}) [ *](.+)", line)
        require(entry is not None, "Malformed model pack checksum entry")
        digest, name = entry.groups()
        require(name not in pins, f"Duplicate model pack checksum entry: {name}")
        pins[name] = digest

    files = {}
    for name in PACK_FILES:
        relative = f"models/bbk/{name}"
        data = read_small(regular_file(root, relative))
        require(pins.get(relative) == sha256_bytes(data), f"BBK pack SHA-256 mismatch: {name}")
        files[name] = data
    manifest = json.loads(files["manifest.json"])
    require(manifest["source"] == revision, "BBK pack source revision mismatch")
    require(manifest["model"] == "Fleetworks MoE" and manifest["checkpoint"] == CHECKPOINT,
            "BBK pack does not declare the Fleetworks MoE checkpoint")
    require(manifest["checkpoint_sha256"] == pins[f"models/bbk/{CHECKPOINT}"],
            "BBK manifest checkpoint SHA-256 mismatch")
    require(type(manifest["checkpoint_version"]) is int and manifest["checkpoint_version"] > 0,
            "BBK manifest checkpoint version is invalid")
    return files, manifest


def check_cpu_venv(venv, root):
    python = venv / "bin/python"
    require((venv / "pyvenv.cfg").is_file() and python.is_file() and os.access(python, os.X_OK),
            "Expected a pre-provisioned Python virtual environment")
    home = root / "python-check"
    home.mkdir(mode=0o700)
    probe = subprocess.run(
        [str(python), "-I", "-B", "-c",
         "import json, sys, torch; print(json.dumps([sys.prefix, torch.__version__, torch.version.cuda]))"],
        cwd=home, env={"HOME": str(home), "TMPDIR": str(home), "CUDA_VISIBLE_DEVICES": ""},
        capture_output=True, text=True, timeout=30, check=False,
    )
    require(probe.returncode == 0, "Cannot import PyTorch from the supplied virtual environment")
    prefix, version, cuda = json.loads(probe.stdout)
    require(Path(prefix).resolve() == venv and isinstance(version, str) and version and cuda is None,
            "Expected CPU PyTorch in the supplied virtual environment")
    return version


def rpc(session, op, args=None, *, registration=None):
    request = {"op": op}
    if args is not None:
        request["args"] = args
    return session.request_json(request, registration=registration)[0]


def register(session):
    ensured = rpc(session, "registration_ensure", {
        "request_id": "bbk3-register",
        "installation_marker": "install-bbk3-qualification-0001",
        "workstation_ip": None,
    })
    return rpc(session, "registration_context", {
        "registration_id": ensured["registration_id"],
        "expected_revision": ensured["revision"],
    })["context"]


@contextmanager
def companion(binary, root, state, phase):
    isolated = root / phase
    isolated.mkdir(mode=0o700)
    session = LocalIpcSession(binary, state, client_name="fleetworks-bbk-recovery", isolated_root=isolated)
    try:
        hello = session.hello()
        require(hello.get("compatible") is True and session.transport_attestation is not None,
                f"{phase}: Embedded IPC handshake failed")
        yield session, hello["capabilities"]["deployment_id"]
        _, exit_code = session.shutdown("bbk3-qualification")
        require(exit_code == 0, f"{phase}: companion exited with status {exit_code}")
    finally:
        session.close_unconditionally()


def wait_for_moe_configuration(session, registration):
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        apps = rpc(session, "apps_list", registration=registration)["apps"]
        app = next((entry for entry in apps if entry["id"] == "bbk"), None)
        if app and app["phase"] == "ready":
            require([value for value in app["capabilities"] if value.startswith("bbk.autopilot.")]
                    == [MOE_CAPABILITY], "Companion did not report the staged MoE configuration")
            return
        require(app is None or app["phase"] != "unavailable", "BBK storage is unavailable")
        time.sleep(0.1)
    raise ValueError("BBK did not become ready within the startup window")


def validate_decisions(receipt, *, checksum, model_version):
    require(type(receipt["accepted"]) is int and receipt["accepted"] > 0
            and receipt["replayed"] is False and receipt.get("rejection") is None,
            "Expected a newly accepted BBK turn")
    decisions = receipt.get("autopilot")
    require(isinstance(decisions, list) and decisions, "No recorded Auto pilot decisions")
    require(decisions[0]["source"] == ("autopilot" if checksum else "fallback"),
            "The first decision has the wrong producer for this pack state")
    for decision in decisions:
        policy = decision["policy"]
        require(type(decision["ran"]) is int and decision["ran"] > 0 and decision.get("hidden", False) is False,
                "Expected a visible, committed Auto pilot decision")
        if checksum and decision["source"] == "autopilot":
            require(policy["checksum"] == checksum and type(policy["model_version"]) is int
                    and policy["model_version"] == model_version and policy["fallback"] is None,
                    "Learned decision does not identify the verified checkpoint")
        else:
            require(decision["source"] == "fallback" and policy["checksum"] is None
                    and policy["model_version"] is None and isinstance(policy["fallback"], str)
                    and bool(policy["fallback"]), "Planner fallback receipt carries invalid model provenance")
            if checksum is None:
                require(policy["fallback"] == "invalid_policy", "Corruption did not report invalid policy")
    actions = [event["source"] for event in receipt["events"] if event["event"] == "action"]
    require(len(actions) == receipt["accepted"] and set(actions) <= {"autopilot", "fallback"},
            "The receipt does not contain its committed Auto pilot actions")
    source = "fallback" if "fallback" in actions else "autopilot"
    require(actions[0] == decisions[0]["source"] and receipt["source"] == source,
            "Turn source does not match the committed action producers")
    return decisions[0]["policy"]


@dataclass
class Play:
    request: dict
    receipt: dict
    history: dict
    evidence: dict


def history(session, registration, request):
    return rpc(session, "bbk_history", {"session": request["session"],
                                        "perspective": request["perspective"]}, registration=registration)


def play(session, registration, phase, *, checksum, model_version):
    roster = [{"kind": "knight", "autopilot": True}]
    view = rpc(session, "bbk_session_create", {
        "request_id": f"bbk3-{phase}", "p1": roster, "p2": roster,
        "simulation": {"mode": "classic", "initial_hour": 12},
    }, registration=registration)
    require(view["ruleset_version"] == 4, "BBK did not start a Classic V4 session")
    request = {"session": view["session"], "perspective": view["first_team"],
               "expected_revision": view["revision"], "controller_epoch": view["controller_epoch"],
               "request_id": "bbk3-first-turn"}
    receipt = rpc(session, "bbk_autopilot", request, registration=registration)
    provenance = validate_decisions(receipt, checksum=checksum, model_version=model_version)
    saved = history(session, registration, request)
    require(saved["session"] == request["session"] and saved["perspective"] == request["perspective"]
            and saved["live_revision"] == receipt["revision"] and saved.get("next_after_turn") is None,
            "Saved history does not match the session and revision of the receipt")
    turns = saved["turns"]
    require(len(turns) == 2 and turns[0]["turn"] == 0 and turns[1]["turn"] == view["turn"]
            and turns[1]["events"] and turns[1]["autopilot"] == receipt["autopilot"],
            "Saved closed turn is missing its events or differs from the recorded decisions")
    return Play(request, receipt, saved, {
        "companion_pid": session.proc.pid,
        "accepted": receipt["accepted"],
        "turn_source": receipt["source"],
        "first_decision_checksum": provenance["checksum"],
        "first_decision_fallback": provenance["fallback"],
        "first_decision_model_version": provenance["model_version"],
        "history_sha256": sha256_bytes(json_bytes(saved)),
    })


def verify_replay(session, registration, earlier):
    saved = json_bytes(earlier.history)
    require(json_bytes(history(session, registration, earlier.request)) == saved,
            "Saved BBK history changed across restart")
    retry = rpc(session, "bbk_autopilot", earlier.request, registration=registration)
    require(retry["replayed"] is True and retry.get("rejection") is None,
            "Retry did not replay the committed turn")
    fields = ("accepted", "revision", "source", "autopilot")
    require(json_bytes({key: retry[key] for key in fields})
            == json_bytes({key: earlier.receipt[key] for key in fields}),
            "Replayed receipt differs from the committed decision record")
    require(json_bytes(history(session, registration, earlier.request)) == saved,
            "Retry changed saved BBK history")


def replace_scratch_checkpoint(model, data):
    require(model.resolve(strict=True) == model, "Scratch model directory was redirected")
    with tempfile.NamedTemporaryFile(dir=model, delete=False) as temporary:
        temporary.write(data)
    # Replacing the directory entry cannot truncate an existing link target.
    Path(temporary.name).replace(model / CHECKPOINT)


def run_recovery(app, models, venv, revision, app_manifest_sha256, pack_sums_sha256):
    binary, binary_sha256, target = verify_companion(app, revision, app_manifest_sha256)
    files, manifest = verified_pack(models, revision, pack_sums_sha256)
    weights = files[CHECKPOINT]
    checkpoint_sha256 = manifest["checkpoint_sha256"]
    model_version = manifest["checkpoint_version"]
    venv = venv.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="fleetworks-bbk3-") as directory:
        root = Path(directory).resolve()
        torch_version = check_cpu_venv(venv, root)
        state = root / "state"
        state.mkdir(mode=0o700)
        model = state / "models/bbk"
        model.mkdir(parents=True)
        for name, data in files.items():
            (model / name).write_bytes(data)
        (model / "venv").symlink_to(venv, target_is_directory=True)
        checkpoint = model / CHECKPOINT

        with companion(binary, root, state, "initial") as (session, deployment):
            registration = register(session)
            wait_for_moe_configuration(session, registration)
            initial = play(session, registration, "initial", checksum=checkpoint_sha256, model_version=model_version)

        replace_scratch_checkpoint(model, b"")
        with companion(binary, root, state, "corrupt") as (session, reopened):
            require(reopened == deployment, "Corrupt phase opened a different deployment")
            wait_for_moe_configuration(session, registration)
            verify_replay(session, registration, initial)
            corrupt = play(session, registration, "corrupt", checksum=None, model_version=model_version)

        replace_scratch_checkpoint(model, weights)
        require(sha256(checkpoint) == checkpoint_sha256, "Restored scratch checkpoint SHA-256 mismatch")
        with companion(binary, root, state, "restored") as (session, reopened):
            require(reopened == deployment, "Restored phase opened a different deployment")
            wait_for_moe_configuration(session, registration)
            verify_replay(session, registration, initial)
            verify_replay(session, registration, corrupt)
            restored = play(session, registration, "restored", checksum=checkpoint_sha256, model_version=model_version)

        phases = {"initial": initial.evidence, "corrupt": corrupt.evidence, "restored": restored.evidence}
        require(len({phase["companion_pid"] for phase in phases.values()}) == 3,
                "Expected three distinct companion processes")
        return {
            "schema_version": 1, "gate": "BBK-3", "status": "passed", "source_sha": revision,
            "native_target": target, "host": {"system": platform.system(), "machine": platform.machine()},
            "app_manifest_sha256": app_manifest_sha256, "companion_sha256": binary_sha256,
            "pack_sums_sha256": pack_sums_sha256, "checkpoint_sha256": checkpoint_sha256,
            "cpu_torch_version": torch_version, "fault": "truncated_scratch_checkpoint",
            "saved_history_and_request_replay": {"corrupt": ["initial"], "restored": ["initial", "corrupt"]},
            "phases": phases,
        }


def hex_argument(length):
    def parse(value):
        value = value.lower()
        if re.fullmatch(rf"[0-9a-f]{{{length}}}", value) is None:
            raise argparse.ArgumentTypeError(f"expected {length} hexadecimal characters")
        return value
    return parse


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, required=True, help="Extracted native app bundle")
    parser.add_argument("--app-manifest-sha256", type=hex_argument(64), required=True,
                        help="Trusted SHA-256 of the app's embedded native manifest")
    parser.add_argument("--workstation-models", type=Path, required=True,
                        help="Extracted workstation-models directory containing SHA256SUMS")
    parser.add_argument("--pack-sums-sha256", type=hex_argument(64), required=True,
                        help="Trusted SHA-256 of the artifact's SHA256SUMS file")
    parser.add_argument("--revision", type=hex_argument(40), required=True, help="Full source commit SHA")
    parser.add_argument("--cpu-venv", type=Path, required=True,
                        help="Pre-provisioned virtual environment with CPU PyTorch")
    args = parser.parse_args()
    try:
        result = run_recovery(args.app, args.workstation_models, args.cpu_venv, args.revision,
                              args.app_manifest_sha256, args.pack_sums_sha256)
    except (KeyError, OSError, TypeError, ValueError, subprocess.SubprocessError) as error:
        print(f"BBK-3 did not pass: {str(error)[:1000]}", file=sys.stderr)
        return 1
    print(json.dumps(result, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
