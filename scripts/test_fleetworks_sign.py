"""Ephemeral, offline signatures. No production keys or credentials are used."""

from datetime import datetime, timedelta, timezone
import hashlib
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path
import tempfile
import unittest
import zipfile
from unittest import mock

try:
    from securesystemslib.signer import CryptoSigner
    from tuf.api.exceptions import UnsignedMetadataError
    from tuf.api.metadata import Root, Metadata
except ModuleNotFoundError as exc:
    raise unittest.SkipTest("Install scripts/requirements-products.txt for the signing checks") from exc

import fleetworks_sign as signer
import fleetworks_packs as packs


def pack_fixture(base, version, revision):
    """Synthetic packs for the updater, signing and publication tests. No runtime binaries."""
    from test_fleetworks_candidate import fixture_datasets

    qa = signer.qa
    helper = unittest.TestCase()
    helper.root = Path(base) / packs.candidate.artifact_version(version)
    helper.root.mkdir()
    try:
        datasets, pins = fixture_datasets(helper)
    finally:
        helper.doCleanups()
    folders = []
    for target in packs.NATIVE_TARGETS:
        bundle = helper.root / ("bundle-" + target)
        folder = helper.root / target
        folders.append(folder)
        host = ("bin" if target in packs.LINUX_NATIVE_TARGETS else "Contents/MacOS") + "/argos-api-host"
        root = packs.candidate._inbox_pack_path(target)
        resources = (bundle / root).parent
        shutil.copytree(datasets, resources / "datasets")
        for model in ("dense", "vigil"):
            path = resources / packs.candidate.MODEL_RESOURCES[model]
            path.parent.mkdir(parents=True)
            path.write_bytes(b"{}")
        binary = bundle / host
        binary.parent.mkdir(parents=True)
        binary.write_bytes(b"synthetic companion")
        binary.chmod(0o755)
        members = {}
        suffix = qa.TARGETS[target][2]
        for name in (qa.WORKER, qa.LISTENER, *qa.GENERATOR_FILES["gpt2-small"],
                     "lib/libtorch_cpu" + suffix, "lib/libc10" + suffix):
            path = bundle / root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(name.encode())
            path.chmod(0o755 if name in qa.EXECUTABLES else 0o644)
            members[name] = qa.sha256(path)
        (bundle / root / qa.MANIFEST).write_text(json.dumps({
            "protocol": 1, "target": target, "files": members, "model_revision": qa.GENERATOR_REVISION,
        }))
        files = {p.relative_to(bundle).as_posix(): qa.sha256(p) for p in sorted(bundle.rglob("*")) if p.is_file()}
        manifest = bundle / packs.candidate.embedded_manifest_path(target)
        manifest.write_text(json.dumps({
            "format": packs.candidate.NATIVE_FORMAT, "version": version, "revision": revision,
            "profile": "release", "dirty": False, "target": target, "files": files, "default_datasets": pins,
            "companion": {"relative_path": host, "sha256": files[host]},
            "inbox_qa_pack": {"relative_path": root, "manifest_sha256": files[root + "/manifest.json"],
                              "model_target": "gpt2-small", "archive_sha256": "a" * 64},
        }))
        packs.split(bundle, target, revision, qa.sha256(manifest), folder, archives=True)
    return folders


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

    def sign(self, rotations=(), **options):
        signer.prepare("nightly", self.base, self.digest, self.base, 11, self.output, rotations, self.base, **options)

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

    def test_managed_nightly_targets_require_a_reviewed_native_plan(self):
        from test_fleetworks_nightly_update import candidate_fixture, HEAD, TEAM, VERSION

        directory = self.base / "prepared"
        folders, receipts = {}, {}
        for target in signer.nightly.NATIVE_TARGETS:
            folders[target], receipts[target] = candidate_fixture(self.base, target, team=TEAM)
        inventory, review = signer.nightly.prepare(directory, folders, receipts, VERSION, HEAD, TEAM)
        inputs = ("nightly", directory, inventory, self.base, 11, self.output)
        with self.assertRaisesRegex(ValueError, "review digest"):
            signer.prepare(*inputs, trust=self.base)
        with self.assertRaisesRegex(ValueError, "does not match approval"):
            signer.prepare(*inputs, trust=self.base, approved_nightly_update_digest="f" * 64)
        self.assertFalse(self.output.exists())
        signer.prepare(*inputs, trust=self.base, approved_nightly_update_digest=review)
        signed = Metadata.from_bytes((self.output / "metadata/targets.json").read_bytes())
        root = Metadata.from_bytes(self.root.read_bytes())
        root.verify_delegate("targets", signed)
        self.assertEqual(len(signed.signed.targets), 10)
        for row in signer.nightly.approved_rows(directory, review):
            target = signed.signed.targets[row["signature"]]
            self.assertEqual((target.length, target.hashes["sha256"]), (row["bytes"], row["sha256"]))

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

    def split_fixtures(self):
        revision = "c" * 40
        return pack_fixture(self.base, "2.1.3-nightly.4.g" + revision, revision)

    def test_optional_packs_bind_review_and_zip_bytes(self):
        folders = self.split_fixtures()
        data, targets = signer.pack_targets("nightly", reversed(folders))
        digest = hashlib.sha256(data).hexdigest()
        self.assertEqual(len(targets), 7)
        items = json.loads(data)["packages"]
        self.assertEqual({(item["target"], item["product"]) for item in items},
                         {(target, name) for target in packs.NATIVE_TARGETS for name in ("embedded", "assistant")})
        for item in items:
            self.assertEqual(sum(row["bytes"] for row in item["files"].values()), item["unpacked_bytes"])
            self.assertTrue(all(row["owner"] == item["product"] for row in item["files"].values()))
        for dirs, approval in ((folders, None), ([], digest), (folders, self.digest)):
            with self.assertRaises(ValueError):
                self.sign(pack_dirs=dirs, approved_packs_digest=approval)
            self.assertFalse(self.output.exists())
        self.sign(pack_dirs=folders, approved_packs_digest=digest)
        signed = Metadata.from_bytes((self.output / "metadata/targets.json").read_bytes())
        Metadata.from_bytes(self.root.read_bytes()).verify_delegate("targets", signed)
        for key, target in targets.items():
            self.assertEqual(signed.signed.targets[key], target)
        for prefix in ("", digest + "."):
            self.assertEqual((self.output / "targets" / (prefix + "packs.json")).read_bytes(), data)

    def test_packs_not_included_by_default(self):
        self.split_fixtures()
        self.sign()
        signed = Metadata.from_bytes((self.output / "metadata/targets.json").read_bytes())
        self.assertEqual(len(signed.signed.targets), 4)
        self.assertNotIn("packs.json", signed.signed.targets)

    def test_reject_partial_preview_mixed_or_modified_pack(self):
        folders = self.split_fixtures()
        for dirs in (folders[:2], folders + folders[:1]):
            with self.assertRaises(ValueError):
                signer.pack_targets("nightly", dirs)
        with self.assertRaises(ValueError):
            signer.pack_targets("stable", folders)
        path = folders[0] / "ownership.json"
        original = path.read_bytes()
        for changes in ({"dirty": True}, {"profile": "debug"}, {"archives": {}}, {"version": "2.0.1-preview"},
                        {"version": "2.1.3-nightly.5.g" + "c" * 40}):
            path.write_text(json.dumps({**json.loads(original), **changes}))
            with self.assertRaises(ValueError):
                signer.pack_targets("nightly", folders)
        path.write_bytes(original)
        archive = next(folders[0].glob("assistant-*.zip"))
        saved = archive.rename(archive.with_suffix(".saved"))
        archive.symlink_to(saved)
        with self.assertRaises(ValueError):
            signer.pack_targets("nightly", folders)
        archive.unlink()
        archive.write_bytes(b"tampered")
        with self.assertRaises(ValueError):
            signer.pack_targets("nightly", folders)

    def test_reject_link_inside_rehashed_archive(self):
        folders = self.split_fixtures()
        receipt = folders[0] / "ownership.json"
        data = json.loads(receipt.read_bytes())
        entry = data["archives"]["embedded"]
        archive = folders[0] / entry["file"]
        with zipfile.ZipFile(archive) as source:
            members = [(member, source.read(member)) for member in source.infolist()]
        members[0][0].external_attr = 0o120755 << 16
        with zipfile.ZipFile(archive, "w") as output:
            for member, payload in members:
                output.writestr(member, payload)
        entry.update(bytes=archive.stat().st_size, sha256=hashlib.sha256(archive.read_bytes()).hexdigest())
        receipt.write_text(json.dumps(data))
        with self.assertRaisesRegex(ValueError, "member type"):
            signer.pack_targets("nightly", folders)

    def test_review_mode_needs_no_keys_and_never_overwrites(self):
        folders = self.split_fixtures()
        output = self.base / "packs.json"
        command = [sys.executable, signer.__file__, "--channel", "nightly", "--write-pack-inventory", output]
        for folder in folders:
            command.extend(["--pack-dir", folder])
        run = subprocess.run(command, capture_output=True, text=True, check=True)
        data, _ = signer.pack_targets("nightly", folders)
        self.assertEqual(output.read_bytes(), data)
        self.assertEqual(run.stdout.strip(), hashlib.sha256(data).hexdigest())
        self.assertNotEqual(subprocess.run(command, capture_output=True).returncode, 0)
        self.assertEqual(output.read_bytes(), data)

    def test_cannot_relabel_dirty_bundle_as_release(self):
        folders = self.split_fixtures()
        folder = folders[0]
        receipt = folder / "ownership.json"
        data = json.loads(receipt.read_bytes())
        entry = data["archives"]["assistant"]
        archive = folder / entry["file"]
        native = packs.candidate.embedded_manifest_path(data["target"])
        with zipfile.ZipFile(archive) as source:
            members = [(member, source.read(member)) for member in source.infolist()]
        with zipfile.ZipFile(archive, "w") as output:
            for member, payload in members:
                if member.filename == native:
                    payload = json.dumps({**json.loads(payload), "dirty": True}).encode()
                    data["bytes_by_owner"]["assistant"] += len(payload) - member.file_size
                    digest = hashlib.sha256(payload).hexdigest()
                    data["source_manifest_sha256"] = digest
                    data["files"][native].update(bytes=len(payload), sha256=digest)
                output.writestr(member, payload)
        entry.update(bytes=archive.stat().st_size, sha256=hashlib.sha256(archive.read_bytes()).hexdigest())
        receipt.write_text(json.dumps(data))
        with self.assertRaisesRegex(ValueError, "Combined release manifest"):
            signer.pack_targets("nightly", folders)
