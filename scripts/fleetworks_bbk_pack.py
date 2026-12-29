#!/usr/bin/env python3
"""Install, verify, or remove a pinned local BBK MoE pack in stopped Embedded state."""

import argparse
from contextlib import contextmanager
from dataclasses import dataclass
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import tempfile


CHECKPOINT = "fleetworks-moe.pt"
PACK_FILES = (CHECKPOINT, "imitated.pt", "runner.py", "features.py", "decision_head.py", "manifest.json")
TELEMETRY = "cloud_telemetry.py"
MAX_PACK_FILE_BYTES = 4 * 1024 * 1024
PACK_SUMS = "SHA256SUMS"
INSTALL_RECEIPT = ".fleetworks-bbk-install.json"
INSTALL_FIELDS = {"schema_version", "source_sha", "pack_sums_sha256", "checkpoint_sha256", "cpu_venv"}
INSTALLED_FILES = {*PACK_FILES, PACK_SUMS, INSTALL_RECEIPT, "venv"}
STATE_LOCK = ".local-backend.lock"
WORKER_VARIANT = "cnn-gnn-gru-tcn"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha256_bytes(data):
    return hashlib.sha256(data).hexdigest()


def hex_argument(length):
    def parse(value):
        value = value.lower()
        if re.fullmatch(rf"[0-9a-f]{{{length}}}", value) is None:
            raise argparse.ArgumentTypeError(f"expected {length} hexadecimal characters")
        return value
    return parse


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


@dataclass(frozen=True)
class VerifiedPack:
    files: dict
    manifest: dict
    sums: bytes


def verified_pack(root, revision, sums_sha256, *, installed=False):
    root = root.resolve(strict=True)
    sums = read_small(regular_file(root, PACK_SUMS))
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
        data = read_small(regular_file(root, name if installed else relative))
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
    # The publisher is executable code. Legacy packs omit it entirely.
    relative = f"models/bbk/{TELEMETRY}"
    module = TELEMETRY if installed else relative
    if "cloud_telemetry_sha256" in manifest:
        data = read_small(regular_file(root, module))
        require(pins.get(relative) == sha256_bytes(data) == manifest["cloud_telemetry_sha256"],
                "BBK telemetry SHA-256 mismatch")
        files[TELEMETRY] = data
    else:
        require(relative not in pins and not os.path.lexists(root / module),
                "Undeclared BBK telemetry module")
    return VerifiedPack(files, manifest, sums)


def cpu_probe(command, directory):
    return subprocess.run(
        command, cwd=directory, stdin=subprocess.DEVNULL,
        env={"HOME": str(directory), "TMPDIR": str(directory), "CUDA_VISIBLE_DEVICES": "",
             "OMP_NUM_THREADS": "1", "MKL_NUM_THREADS": "1"},
        capture_output=True, text=True, timeout=30, check=False,
    )


def check_cpu_venv(venv, root):
    python = venv / "bin/python"
    require((venv / "pyvenv.cfg").is_file() and python.is_file() and os.access(python, os.X_OK),
            "Expected a pre-provisioned Python virtual environment")
    home = root / "python-check"
    home.mkdir(mode=0o700)
    probe = cpu_probe(
        [str(python), "-I", "-B", "-c",
         "import json, sys, torch; "
         "print(json.dumps([sys.prefix, torch.__version__, torch.version.cuda, torch.version.hip]))"],
        home,
    )
    require(probe.returncode == 0, "Cannot import PyTorch from the supplied virtual environment")
    prefix, version, cuda, hip = json.loads(probe.stdout)
    require(Path(prefix).resolve() == venv and isinstance(version, str) and version and cuda is None and hip is None,
            "Expected CPU PyTorch in the supplied virtual environment")
    return version


def check_worker(model, manifest, root):
    home = root / "worker-check"
    home.mkdir(mode=0o700)
    python = model / "venv/bin/python"
    probe = cpu_probe(
        [str(python), "-E", "-s", "-B", str(model / "runner.py"), "serve", "--variant", WORKER_VARIANT,
         "--checkpoint", str(model / CHECKPOINT), "--live"],
        home,
    )
    require(probe.returncode == 0, "BBK worker failed to load the pinned checkpoint with CPU PyTorch")
    reply = json.loads(probe.stdout)
    require(isinstance(reply, dict) and reply.get("ready") is True and reply.get("variant") == WORKER_VARIANT
            and type(reply.get("version")) is int and reply["version"] == manifest["checkpoint_version"],
            "BBK worker readiness does not match the pinned checkpoint version and variant")


def check_owned_dir(path, *, private):
    info = path.lstat()
    forbidden = 0o077 if private else 0o022
    require(stat.S_ISDIR(info.st_mode) and info.st_uid == os.geteuid() and not (info.st_mode & forbidden),
            f"Expected a safely owned directory: {path}")


@contextmanager
def stopped_workspace(root):
    check_owned_dir(root, private=True)
    root = root.resolve(strict=True)
    fd = os.open(root / STATE_LOCK, os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW | os.O_NONBLOCK, 0o600)
    try:
        info = os.fstat(fd)
        require(stat.S_ISREG(info.st_mode) and info.st_uid == os.geteuid()
                and info.st_nlink == 1 and not (info.st_mode & 0o077),
                "Embedded state lock is not a private owned file")
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise ValueError("Stop the Embedded companion before changing or verifying its BBK pack") from error
        yield root
    finally:
        os.close(fd)


def managed_receipt(model):
    check_owned_dir(model, private=True)
    installed = {path.name for path in model.iterdir()}
    require(installed in (INSTALLED_FILES, INSTALLED_FILES | {TELEMETRY}),
            "BBK directory is unmanaged or contains unexpected files")
    for name in installed - {"venv"}:
        path = regular_file(model, name)
        info = path.lstat()
        require(info.st_uid == os.geteuid() and info.st_nlink == 1 and not (info.st_mode & 0o077),
                f"Installed BBK file is not private and owned: {name}")
    receipt = json.loads(read_small(model / INSTALL_RECEIPT))
    require(isinstance(receipt, dict) and receipt.keys() == INSTALL_FIELDS
            and type(receipt["schema_version"]) is int and receipt["schema_version"] in (1, 2),
            "BBK installation receipt is invalid")
    # Do not adopt or remove an extra file dropped beside a legacy worker.
    require((receipt["schema_version"] == 2) == (TELEMETRY in installed),
            "BBK installation contains missing or unexpected files")
    for field, length in [("source_sha", 40), ("pack_sums_sha256", 64), ("checkpoint_sha256", 64)]:
        require(isinstance(receipt[field], str) and re.fullmatch(rf"[0-9a-f]{{{length}}}", receipt[field]),
                f"BBK installation receipt has an invalid {field}")
    venv = model / "venv"
    require(isinstance(receipt["cpu_venv"], str) and Path(receipt["cpu_venv"]).is_absolute()
            and venv.is_symlink() and venv.readlink() == Path(receipt["cpu_venv"]),
            "BBK virtual environment link differs from the installation receipt")
    return receipt


def verify_installed(model, revision, sums_sha256):
    receipt = managed_receipt(model)
    require(receipt["source_sha"] == revision and receipt["pack_sums_sha256"] == sums_sha256,
            "Installed BBK receipt does not match the requested revision and checksum list")
    pack = verified_pack(model, revision, sums_sha256, installed=True)
    require(receipt["checkpoint_sha256"] == pack.manifest["checkpoint_sha256"],
            "Installed BBK receipt does not match the verified checkpoint")
    venv = Path(receipt["cpu_venv"])
    require(venv == venv.resolve(strict=True), "BBK virtual environment path was redirected")
    with tempfile.TemporaryDirectory(prefix="fleetworks-bbk-check-") as temporary:
        root = Path(temporary).resolve()
        version = check_cpu_venv(venv, root)
        check_worker(model, pack.manifest, root)
    return {**receipt, "cpu_torch_version": version}


def write_private(path, data):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "wb") as output:
        output.write(data)
        output.flush()
        os.fsync(output.fileno())


def sync_dir(directory):
    fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def install(model, source, revision, sums_sha256, venv):
    venv = venv.resolve(strict=True)
    if model.exists() or model.is_symlink():
        receipt = managed_receipt(model)
        require(receipt["source_sha"] == revision and receipt["pack_sums_sha256"] == sums_sha256
                and receipt["cpu_venv"] == str(venv), "Remove the managed BBK pack before installing a different pack")
        return {"status": "already_installed", **verify_installed(model, revision, sums_sha256)}

    pack = verified_pack(source, revision, sums_sha256)
    receipt = {"schema_version": 2 if TELEMETRY in pack.files else 1,
               "source_sha": revision, "pack_sums_sha256": sums_sha256,
               "checkpoint_sha256": pack.manifest["checkpoint_sha256"], "cpu_venv": str(venv)}
    with tempfile.TemporaryDirectory(prefix=".bbk-install-", dir=model.parent) as directory:
        work = Path(directory)
        version = check_cpu_venv(venv, work)
        staged = work / "pack"
        staged.mkdir(mode=0o700)
        for name, data in pack.files.items():
            write_private(staged / name, data)
        write_private(staged / PACK_SUMS, pack.sums)
        write_private(staged / INSTALL_RECEIPT, (json.dumps(receipt, sort_keys=True) + "\n").encode("utf-8"))
        (staged / "venv").symlink_to(venv, target_is_directory=True)
        check_worker(staged, pack.manifest, work)
        verified_pack(staged, revision, sums_sha256, installed=True)
        require(managed_receipt(staged) == receipt, "BBK installation receipt changed during validation")
        sync_dir(staged)
        require(not model.exists() and not model.is_symlink(), "BBK pack path appeared during installation")
        staged.rename(model)
        sync_dir(model.parent)
    return {"status": "installed", **receipt, "cpu_torch_version": version}


def remove(model):
    if not model.exists() and not model.is_symlink():
        return {"status": "absent"}
    receipt = managed_receipt(model)
    with tempfile.TemporaryDirectory(prefix=".bbk-remove-", dir=model.parent) as temporary:
        model.rename(Path(temporary) / "pack")
        sync_dir(model.parent)
    return {"status": "removed", "checkpoint_sha256": receipt["checkpoint_sha256"]}


def run(args):
    with stopped_workspace(args.state_root) as root:
        models = root / "models"
        if args.action == "install":
            try:
                models.mkdir(mode=0o700)
            except FileExistsError:
                pass
        if args.action == "remove" and not models.exists() and not models.is_symlink():
            return {"status": "absent"}
        check_owned_dir(models, private=False)
        model = models / "bbk"
        if args.action == "install":
            return install(model, args.workstation_models, args.revision, args.pack_sums_sha256, args.cpu_venv)
        if args.action == "verify":
            return {"status": "verified", **verify_installed(model, args.revision, args.pack_sums_sha256)}
        return remove(model)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--state-root", type=Path, required=True, help="Existing private Embedded state directory")
    actions = parser.add_subparsers(dest="action", required=True)
    install_parser = actions.add_parser("install", help="Validate dependencies and atomically install a pack")
    verify_parser = actions.add_parser("verify", help="Verify the installed pack and its CPU worker")
    actions.add_parser("remove", help="Remove a pack installed by this CLI")
    for action in [install_parser, verify_parser]:
        action.add_argument("--revision", type=hex_argument(40), required=True, help="Full companion source commit SHA")
        action.add_argument("--pack-sums-sha256", type=hex_argument(64), required=True,
                            help="Trusted digest of the model artifact's SHA256SUMS file")
    install_parser.add_argument("--workstation-models", type=Path, required=True,
                                help="Extracted workstation-models directory")
    install_parser.add_argument("--cpu-venv", type=Path, required=True,
                                help="Existing Python virtual environment with CPU PyTorch")
    args = parser.parse_args(argv)
    try:
        result = run(args)
    except (KeyError, OSError, TypeError, ValueError, subprocess.SubprocessError) as error:
        print(f"BBK pack {args.action} failed: {str(error)[:1000]}", file=sys.stderr)
        return 1
    print(json.dumps(result, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
