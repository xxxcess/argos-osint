"""Create unsigned executable bytes and sign only their ephemeral TUF inventory."""

from datetime import datetime, timedelta, timezone
from hashlib import sha256
import json
from pathlib import Path
import sys
from zipfile import ZipFile

sys.path.insert(0, str(Path(__file__).resolve().parents[4] / "scripts"))

from fleetworks_sign import signed_role
from test_fleetworks_sign import SigningTests
from tuf.api.metadata import MetaFile, Metadata, Snapshot, TargetFile, Targets, Timestamp


def repository(base, root, name, number, *, wrong_channel=False, expired=False):
    output = base / name
    metadata = output / "metadata"
    targets = output / "targets"
    metadata.mkdir(parents=True)
    targets.mkdir()
    platform = "x86_64-unknown-linux-gnu"
    revision = "a" * 40
    version = f"1.0.1-nightly.{number}.g{revision}"
    asset = f"bbk-{version}-{platform}.zip"
    program = b"test-only bytes; never execute\n"
    with ZipFile(output / asset, "w") as archive:
        archive.writestr("bin/fleetworks-bbk", program)
    payload = TargetFile.from_file(asset, str(output / asset), ["sha256"])
    github = "https://github.com/xxxcess/argos-osint/releases"
    tag = f"venture-update-platform-{platform}-v{version}"
    entry = {
        "product": "bbk", "version": version, "revision": revision,
        "channel": "stable" if wrong_channel else "nightly",
        "os": "linux", "arch": "x86_64", "format": "zip", "signature": asset,
        "url": f"{github}/download/{tag}/{asset}", "notes": f"{github}/tag/{tag}",
        "bytes": payload.length, "unpacked_bytes": len(program), "staging_bytes": len(program),
        "sha256": payload.hashes["sha256"], "executable_sha256": sha256(program).hexdigest(),
        "minimum_os": "glibc 2.17", "launcher_min": "1.0.0", "launcher_max": "1.9.9",
        "schema": 1, "protocol_min": 1, "protocol_max": 1, "rollout": "active",
        "dependencies": [],
    }
    data = json.dumps({"format": 3, "packages": [entry]}).encode()
    catalog = TargetFile.from_data("products.json", data, ["sha256"])
    expires = datetime.now(timezone.utc) + timedelta(days=1)
    roles = Targets(
        version=number, expires=expires, targets={"products.json": catalog, asset: payload},
    )
    targets_bytes = signed_role(root, roles, base)
    snap = Snapshot(
        version=number, expires=expires,
        meta={"targets.json": MetaFile.from_data(number, targets_bytes, ["sha256"])},
    )
    snapshot_bytes = signed_role(root, snap, base)
    ts = Timestamp(
        version=number, expires=expires - timedelta(days=2) if expired else expires,
        snapshot_meta=MetaFile.from_data(number, snapshot_bytes, ["sha256"]),
    )
    (metadata / "1.root.json").write_bytes(root.to_bytes())
    for kind, content in (("targets", targets_bytes), ("snapshot", snapshot_bytes)):
        (metadata / f"{kind}.json").write_bytes(content)
        (metadata / f"{number}.{kind}.json").write_bytes(content)
    (metadata / "timestamp.json").write_bytes(signed_role(root, ts, base))
    (targets / "products.json").write_bytes(data)
    (targets / (catalog.hashes["sha256"] + ".products.json")).write_bytes(data)


def main(base):
    signer = SigningTests()
    signer.base = base
    bootstrap = base / "nightly.root.json"
    signer.make_root(bootstrap, 1)
    root = Metadata.from_bytes(bootstrap.read_bytes())
    repository(base, root, "first", 1)
    repository(base, root, "second", 2)
    repository(base, root, "wrong-channel", 3, wrong_channel=True)
    repository(base, root, "expired", 4, expired=True)


if __name__ == "__main__":
    main(Path(sys.argv[1]))
