#!/usr/bin/env python3
"""Verify a frozen promotion inventory against independently pinned qualification.

The evaluator supplies the aggregate receipt's SHA-256 through an independent
channel. Obtain the current revocation file's SHA-256 from the release owner.
The caller supplies the expected candidate revision, an immutable artifact
directory, and three UTF-8 JSON files.

* The inventory uses schema fleetworks-model-inventory-1 and contains revision
  and checkpoints. checkpoints maps assistant, bbk, complete_dense, sampled_dense
  and vigil to lists, empty for components with no promotions. Each row has
  weights and encoder (paths under the artifact root), checkpoint_sha256 and
  encoder_sha256. At least one promotion is required.
* The receipt uses schema fleetworks-model-qualification-1 and contains
  inventory_sha256 and checkpoints. checkpoints uses the same component keys.
  Each row has checkpoint_sha256, encoder_sha256, panel_sha256, protocol_sha256,
  evaluator_sha256 and true values for qualified, independent_panel and
  encoder_compatible.
* The revocation file uses schema fleetworks-model-revocations-1 and contains
  revoked_checkpoint_sha256s. The list is required, including when empty.

Verification binds the evaluator's aggregate assertions to artifacts. The
evaluator retains the private panel, labels and detailed results.
"""

import argparse
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import re
import stat


COMPONENTS = ("assistant", "bbk", "complete_dense", "sampled_dense", "vigil")
JSON_LIMIT = 1024 * 1024
INVENTORY_ROW = {"weights", "checkpoint_sha256", "encoder", "encoder_sha256"}
RECEIPT_DIGESTS = {"checkpoint_sha256", "encoder_sha256", "panel_sha256",
                   "protocol_sha256", "evaluator_sha256"}
RECEIPT_CHECKS = {"qualified", "independent_panel", "encoder_compatible"}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(value, name, length=64):
    require(isinstance(value, str) and re.fullmatch(rf"[0-9a-f]{{{length}}}", value),
            f"invalid {name}")
    return value


def fields(value, expected, name):
    require(isinstance(value, dict) and value.keys() == expected, f"invalid {name} fields")


def unique_object(pairs):
    value = dict(pairs)
    require(len(value) == len(pairs), "duplicate JSON key")
    return value


def load(path, expected, schema, expected_fields, name):
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        require(stat.S_ISREG(os.fstat(stream.fileno()).st_mode), f"invalid {name} file")
        body = stream.read(JSON_LIMIT + 1)
    require(len(body) <= JSON_LIMIT, f"{name} exceeds the JSON size limit")
    require(hashlib.sha256(body).hexdigest() == expected, f"{name} SHA-256 mismatch")
    value = json.loads(body.decode("utf-8"), object_pairs_hook=unique_object)
    fields(value, expected_fields | {"schema"}, name)
    require(value["schema"] == schema, f"invalid {name} schema")
    return value


def artifact_digest(root_fd, path, name):
    require(isinstance(path, str), f"invalid {name} path")
    parts = path.split("/")
    require(all(part not in ("", ".", "..") for part in parts) and "\0" not in path,
            f"invalid {name} path")
    # Walk by descriptor so symlinks cannot redirect reads outside the candidate.
    with ExitStack() as opened:
        parent = root_fd
        for part in parts[:-1]:
            parent = os.open(part, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=parent)
            opened.callback(os.close, parent)
        fd = os.open(parts[-1], os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=parent)
        with os.fdopen(fd, "rb") as stream:
            info = os.fstat(stream.fileno())
            require(stat.S_ISREG(info.st_mode) and info.st_size > 0, f"invalid {name} file")
            hashed = hashlib.sha256()
            block = memoryview(bytearray(min(info.st_size, 256 * 1024)))
            while size := stream.readinto(block):
                hashed.update(block[:size])
            return hashed.hexdigest()


def checkpoint_rows(value, expected, name):
    fields(value, set(COMPONENTS), name)
    rows = {}
    for component in COMPONENTS:
        require(isinstance(value[component], list), f"invalid {name} list for {component}")
        for row in value[component]:
            fields(row, expected, f"{component} {name} row")
            key = (component, digest(row["checkpoint_sha256"], "checkpoint_sha256"))
            require(key not in rows, f"duplicate {name} checkpoint for {component}")
            rows[key] = row
    return rows


def verify(artifact_root, inventory_path, receipt_path, revocations_path, *, revision,
           receipt_sha256, revocations_sha256):
    revision = digest(revision, "candidate revision", 40)
    receipt_sha256 = digest(receipt_sha256, "independent receipt pin")
    revocations_sha256 = digest(revocations_sha256, "revocations pin")
    receipt = load(receipt_path, receipt_sha256, "fleetworks-model-qualification-1",
                   {"inventory_sha256", "checkpoints"}, "independent receipt")
    inventory_sha256 = digest(receipt["inventory_sha256"], "inventory_sha256")
    inventory = load(inventory_path, inventory_sha256, "fleetworks-model-inventory-1",
                     {"revision", "checkpoints"}, "inventory")
    require(inventory["revision"] == revision, "inventory revision differs from candidate revision")
    revocations = load(revocations_path, revocations_sha256, "fleetworks-model-revocations-1",
                       {"revoked_checkpoint_sha256s"}, "revocations")
    revoked_digests = revocations["revoked_checkpoint_sha256s"]
    require(isinstance(revoked_digests, list), "invalid revocation list")
    revoked = {digest(value, "revoked checkpoint SHA-256") for value in revoked_digests}
    require(len(revoked) == len(revoked_digests), "duplicate revoked checkpoint SHA-256")

    entries = checkpoint_rows(inventory["checkpoints"], INVENTORY_ROW, "inventory")
    receipts = checkpoint_rows(receipt["checkpoints"], RECEIPT_DIGESTS | RECEIPT_CHECKS, "receipt")
    require(entries, "inventory declares no promotions")
    require(entries.keys() == receipts.keys(), "independent receipt does not match promoted checkpoints")

    root_fd = os.open(artifact_root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        for key in sorted(entries):
            component, checkpoint = key
            entry, evaluation = entries[key], receipts[key]
            name = f"{component} checkpoint {checkpoint}"
            require(checkpoint not in revoked, f"{name} is revoked")
            for field in sorted(RECEIPT_DIGESTS):
                digest(evaluation[field], f"{name} receipt {field}")
            for field in sorted(RECEIPT_CHECKS):
                require(evaluation[field] is True, f"{name} receipt requires {field}")
            encoder = digest(entry["encoder_sha256"], f"{name} encoder SHA-256")
            require(evaluation["encoder_sha256"] == encoder, f"{name} receipt encoder mismatch")
            require(artifact_digest(root_fd, entry["encoder"], f"{name} encoder") == encoder,
                    f"{name} encoder SHA-256 mismatch")
            require(artifact_digest(root_fd, entry["weights"], f"{name} weights") == checkpoint,
                    f"{name} weights SHA-256 mismatch")
    finally:
        os.close(root_fd)

    return {
        "status": "verified",
        "revision": revision,
        "inventory_sha256": inventory_sha256,
        "receipt_sha256": receipt_sha256,
        "revocations_sha256": revocations_sha256,
        "promoted_checkpoints": len(entries),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--artifact-root", type=Path, required=True)
    parser.add_argument("--inventory", type=Path, required=True)
    parser.add_argument("--receipt", type=Path, required=True)
    parser.add_argument("--revocations", type=Path, required=True)
    parser.add_argument("--revision", required=True, help="full SHA of the frozen release candidate")
    parser.add_argument("--receipt-sha256", required=True, help="pin from the independent evaluator")
    parser.add_argument("--revocations-sha256", required=True, help="current pin from the release owner")
    args = parser.parse_args()
    try:
        result = verify(args.artifact_root, args.inventory, args.receipt, args.revocations,
                        revision=args.revision, receipt_sha256=args.receipt_sha256,
                        revocations_sha256=args.revocations_sha256)
    except (OSError, ValueError, RecursionError) as error:
        parser.error(str(error))
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
