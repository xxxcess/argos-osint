#!/usr/bin/env python3
"""Validate the packaged Embedded Inbox QA transport and turn evidence."""

import argparse
import json
from pathlib import Path
import re

EMBEDDED_TRANSPORT = "embedded-unix-socket"
SOCKET_EVIDENCE = {
    "transport": EMBEDDED_TRANSPORT,
    "socket_family": "unix",
    "socket_type": "stream",
    "protocol_version": 2,
    "min_protocol_version": 2,
    "dataset_upload_chunk_bytes": 262144,
    "dataset_upload_window": 4,
}
MAX_EVIDENCE_BYTES = 64 * 1024


def require_embedded_smoke(evidence, *, target, head, graphical=False):
    """Require the exact packaged handshake and two distinct terminal results."""
    if (not isinstance(evidence, dict) or evidence.get("target") != target
            or evidence.get("source_sha") != head or evidence.get("runtime") != EMBEDDED_TRANSPORT):
        raise ValueError("Inbox QA socket evidence identifies a different package or transport")
    attestation = evidence.get("transport_attestation")
    if (not isinstance(attestation, dict) or any(
            type(attestation.get(field)) is not type(expected) or attestation[field] != expected
            for field, expected in SOCKET_EVIDENCE.items()
    )):
        raise ValueError("Inbox QA socket evidence is missing the negotiated Unix stream handshake")
    if evidence.get("terminal_state") != "answered" or evidence.get("cancelled_terminal_state") != "canceled":
        raise ValueError("Inbox QA smoke requires both an answer and a canceled turn")
    counts = ("terminal_events", "cancelled_terminal_events")
    if not graphical:
        counts += ("model_pid_count",)
    if any(type(evidence.get(field)) is not int or evidence[field] != 1 for field in counts):
        raise ValueError("Inbox QA smoke did not observe exactly one worker or terminal result")
    if graphical and (target != "x86_64-unknown-linux-gnu" or evidence.get("graphical") != "x11"
                      or evidence.get("first_citation_while_running") is not True
                      or evidence.get("stop_while_running") is not True):
        raise ValueError("Inbox QA window did not show the first citation and allow Stop during inference")


def build_release_receipt(evidence, pack, *, target, head, version, native_archive_sha256):
    """Keep the verified dialogue and exact archive identities for publication."""
    require_embedded_smoke(evidence, target=target, head=head)
    if evidence.get("generated_dialogue") is not True:
        raise ValueError("Inbox QA release requires verified generated dialogue")
    if (not isinstance(pack, dict) or pack.get("target") != target or pack.get("source_sha") != head
            or pack.get("chat_model") != "gpt2-small"
            or not isinstance(pack.get("model_revision"), str)
            or not re.fullmatch(r"[0-9a-f]{40}", pack["model_revision"])
            or type(pack.get("archive_bytes")) is not int or pack["archive_bytes"] <= 0
            or any(not isinstance(digest, str) or not re.fullmatch(r"[0-9a-f]{64}", digest) for digest in (
                pack.get("archive_sha256"), pack.get("manifest_sha256"), native_archive_sha256,
            ))):
        raise ValueError("Inbox QA release pack identity differs from the verified smoke")
    proof_fields = ("runtime", "transport_attestation", "model_pid_count", "terminal_state",
                    "terminal_events", "cancelled_terminal_state", "cancelled_terminal_events",
                    "generated_dialogue")
    return {
        "target": target, "source_sha": head, "version": version, "status": "passed",
        "archive": f"Fleetworks-Inbox-QA-Pack-{target}.tar.gz",
        "native_archive_sha256": native_archive_sha256,
        **{field: pack[field] for field in ("model_revision", "archive_bytes",
                                            "archive_sha256", "manifest_sha256")},
        **{field: evidence[field] for field in proof_fields},
    }


def read_json(path):
    with path.open("rb") as evidence_file:
        evidence = evidence_file.read(MAX_EVIDENCE_BYTES + 1)
    if not 0 < len(evidence) <= MAX_EVIDENCE_BYTES:
        raise ValueError("Inbox QA smoke evidence exceeds its permitted size")
    return json.loads(evidence)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--target", required=True)
    parser.add_argument("--head", required=True)
    parser.add_argument("--graphical", action="store_true")
    parser.add_argument("--pack-digests", type=Path)
    parser.add_argument("--native-archive-sha256")
    parser.add_argument("--release-version")
    parser.add_argument("--release-receipt", type=Path)
    args = parser.parse_args()
    evidence = read_json(args.evidence)
    release_fields = (args.pack_digests, args.native_archive_sha256,
                      args.release_version, args.release_receipt)
    if any(release_fields):
        if not all(release_fields) or args.graphical:
            parser.error("Release receipts require pack digests, native digest, version and output")
        receipt = build_release_receipt(
            evidence, read_json(args.pack_digests), target=args.target, head=args.head,
            version=args.release_version, native_archive_sha256=args.native_archive_sha256,
        )
        with args.release_receipt.open("x", encoding="utf-8") as output:
            json.dump(receipt, output, sort_keys=True)
            output.write("\n")
    else:
        require_embedded_smoke(evidence, target=args.target, head=args.head, graphical=args.graphical)


if __name__ == "__main__":
    main()
