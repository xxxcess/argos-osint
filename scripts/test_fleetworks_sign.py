"""Ephemeral, offline signatures. No production keys or credentials are used."""

from datetime import datetime, timedelta, timezone
import hashlib
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

try:
    from securesystemslib.signer import CryptoSigner
    from tuf.api.exceptions import UnsignedMetadataError
    from tuf.api.metadata import Root, Metadata
except ModuleNotFoundError as exc:
    raise unittest.SkipTest("Install scripts/requirements-products.txt for the signing checks") from exc

import fleetworks_sign as signer


class SigningTests(unittest.TestCase):
    def setUp(self):
        self.env = mock.patch.dict(os.environ, GITHUB_ACTIONS="")
        self.env.start()
        self.addCleanup(self.env.stop)
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.base = Path(folder.name)
        self.root = self.base / "nightly.root.json"
        self.output = self.base / "repository"
        self.root_key = self.make_root(self.root, 1)
        sha = "a" * 40
        version = "1.0.0-nightly.1.g" + sha
        items = []
        for system, arch in (("linux", "x86_64"), ("macos", "aarch64"), ("macos", "x86_64")):
            platform = "unknown-linux-gnu" if system == "linux" else "apple-darwin"
            name = f"bbk-{version}-{arch}-{platform}.zip"
            (self.base / name).write_bytes(b"fixture")
            items.append({"signature": name, "product": "bbk", "version": version, "channel": "nightly",
                          "revision": sha, "rollout": "paused", "arch": arch, "os": system, "format": "zip",
                          "bytes": 7, "sha256": hashlib.sha256(b"fixture").hexdigest()})
        data = json.dumps({"format": 3, "packages": items}).encode()
        (self.base / "products.json").write_bytes(data)
        self.digest = hashlib.sha256(data).hexdigest()

    def make_root(self, path, version, previous=None):
        root = Metadata(Root(version=version, expires=datetime.now(timezone.utc) + timedelta(days=90)))
        private = CryptoSigner.generate_ed25519()
        root.signed.add_key(private.public_key, "root")
        for role in ("targets", "snapshot", "timestamp"):
            key = CryptoSigner.generate_ed25519()
            root.signed.add_key(key.public_key, role)
            pem = self.base / (key.public_key.keyid + ".pem")
            pem.write_bytes(key.private_bytes)
            pem.chmod(0o600)
        root.sign(private)
        if previous:
            root.sign(previous, append=True)
        path.write_bytes(root.to_bytes())
        return private

    def sign(self, rotations=()):
        signer.prepare("nightly", self.base, self.digest, self.base, 11, self.output, rotations, self.base)

    def test_rotation_and_consistent_snapshot(self):
        rotation = self.base / "2.root.json"
        self.make_root(rotation, 2, self.root_key)
        self.sign([rotation])
        metadata = self.output / "metadata"
        root = Metadata.from_bytes(rotation.read_bytes())
        for role in ("targets", "snapshot", "timestamp"):
            document = Metadata.from_bytes((metadata / (role + ".json")).read_bytes())
            root.verify_delegate(role, document)
            self.assertEqual(document.signed.version, 11)
        self.assertEqual((self.output / "targets" / (self.digest + ".products.json")).read_bytes(),
                         (self.base / "products.json").read_bytes())
        self.assertTrue((metadata / "11.snapshot.json").is_file())
        self.assertTrue((metadata / "1.root.json").is_file())
        with self.assertRaises(ValueError):
            self.sign()

    def test_untrusted_rotation_or_damaged_package_emits_nothing(self):
        rotation = self.base / "2.root.json"
        self.make_root(rotation, 2)
        with self.assertRaises(UnsignedMetadataError):
            self.sign([rotation])
        next(self.base.glob("*.zip")).write_bytes(b"corrupt")
        with self.assertRaises(ValueError):
            self.sign()
        self.assertFalse(self.output.exists())

    def test_only_explicit_rollback_targets_are_preserved(self):
        self.sign()
        old = self.output / "metadata/targets.json"
        name = next(self.base.glob("*.zip")).name
        prior = Metadata.from_bytes(old.read_bytes())
        root = Metadata.from_bytes(self.root.read_bytes())
        targets = {}
        signer.retain_targets(root, old, [name], targets, "nightly", 12)
        self.assertEqual(targets, {name: prior.signed.targets[name]})
        for requested, channel, version in ((name, "nightly", 11), (name, "stable", 12),
                                            ("unknown.zip", "nightly", 12)):
            with self.assertRaises(ValueError):
                signer.retain_targets(root, old, [requested], {}, channel, version)

    def test_changed_approval_or_missing_role(self):
        with self.assertRaises(ValueError):
            with mock.patch.object(self, "digest", "a" * 64):
                self.sign()
        next(self.base.glob("*.pem")).unlink()
        with self.assertRaises(UnsignedMetadataError):
            self.sign()
        self.assertFalse(self.output.exists())
