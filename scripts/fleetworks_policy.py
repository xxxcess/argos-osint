"""Select a qualified sampled Dataset Studio policy for the next Embedded startup."""

import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import tempfile


MAX_BYTES = 256 * 1024
BUNDLED = "bundled"
DEFAULT = {"schema": 1, "active": BUNDLED, "previous": BUNDLED}


def check_directory(path, private=False):
    info = path.lstat()
    if (not stat.S_ISDIR(info.st_mode) or info.st_uid != os.geteuid()
            or info.st_mode & (0o077 if private else 0o022)):
        raise ValueError(f"unsafe directory {path}")


def read_file(path, limit=MAX_BYTES, private=True):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        info = os.fstat(fd)
        if not stat.S_ISREG(info.st_mode):
            raise ValueError("expected a regular file")
        if private and (info.st_uid != os.geteuid() or info.st_mode & 0o077 or info.st_nlink != 1):
            raise ValueError("expected a private registry file")
        data = stream.read(limit + 1)
        if len(data) > limit:
            raise ValueError("oversized file")
        return data


def replace(path, data, trainer=None):
    """Publish only the same bytes that passed the Rust runtime's admission checks."""
    fd, name = tempfile.mkstemp(dir=path.parent)
    try:
        with os.fdopen(fd, "wb") as out:
            out.write(data)
            out.flush()
            os.fsync(out.fileno())
        if trainer is not None:
            subprocess.run([trainer.resolve(strict=True), "validate-sampled-policy", "--input", name],
                           check=True, stdout=subprocess.DEVNULL, timeout=60)
            if read_file(name) != data:
                raise ValueError("candidate changed during validation")
        os.replace(name, path)
        directory = os.open(path.parent, os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            os.fsync(directory)
        finally:
            os.close(directory)
    finally:
        Path(name).unlink(missing_ok=True)


def valid_digest(value):
    return isinstance(value, str) and re.fullmatch("[0-9a-f]{64}", value)


def read_registry(path):
    try:
        entry = json.loads(read_file(path, limit=1024))
    except FileNotFoundError:
        return DEFAULT
    if (not isinstance(entry, dict) or entry.keys() != DEFAULT.keys()
            or type(entry["schema"]) is not int or entry["schema"] != 1
            or any(entry[k] != BUNDLED and not valid_digest(entry[k]) for k in ("active", "previous"))):
        raise ValueError("invalid registry")
    return entry


def verify(directory, version):
    if version != BUNDLED:
        data = read_file(directory / f"{version}.json")
        if hashlib.sha256(data).hexdigest() != version:
            raise ValueError("installed digest mismatch")


def select(args):
    root = args.state_root
    check_directory(root, private=True)
    # Serialize operator changes. The running companion reads one atomic snapshot
    # and keeps its own in-memory policy until the operator restarts Embedded.
    fd = os.open(root, os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX)
        directory = root
        for part in ("models", "sampled"):
            directory = directory / part
            if args.action != "status":
                directory.mkdir(mode=0o700, exist_ok=True)
            try:
                check_directory(directory)
            except FileNotFoundError:
                if args.action == "status":
                    return DEFAULT
                raise
        path = directory / "registry.json"
        if args.action == "bundled":
            # Explicit recovery also repairs an unreadable pointer.
            result = DEFAULT
        else:
            current = read_registry(path)
            if args.action == "status":
                verify(directory, current["active"])
                return current
            if args.action == "rollback":
                target = current["previous"]
                verify(directory, target)
            else:
                target = args.sha256
                data = read_file(args.candidate, private=False)
                if not valid_digest(target) or hashlib.sha256(data).hexdigest() != target:
                    raise ValueError("candidate SHA-256 mismatch")
                replace(directory / f"{target}.json", data, args.trainer)
            if current["active"] == target:
                return current
            result = {"schema": 1, "active": target, "previous": current["active"]}
        replace(path, (json.dumps(result) + "\n").encode())
        return result
    finally:
        os.close(fd)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--state-root", required=True, type=Path, help="Existing private Embedded state directory")
    actions = parser.add_subparsers(dest="action", required=True)
    install = actions.add_parser("install", help="Validate and select a candidate by its trusted SHA-256")
    install.add_argument("candidate", type=Path)
    install.add_argument("--trainer", required=True, type=Path, help="Trusted bbk-trainer executable")
    install.add_argument("--sha256", required=True)
    actions.add_parser("status", help="Report disk selection and verify active file integrity")
    actions.add_parser("rollback", help="Swap active and previous selections")
    actions.add_parser("bundled", help="Reset both selections to the bundled policy")
    args = parser.parse_args(argv)
    try:
        print(json.dumps(select(args), sort_keys=True))
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
