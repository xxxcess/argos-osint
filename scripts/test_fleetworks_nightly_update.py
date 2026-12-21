"""Offline tests for immutable Nightly update release candidates."""

import json
from pathlib import Path, PurePosixPath
import tempfile
import unittest
from unittest import mock

import fleetworks_nightly_publish as publication
import fleetworks_nightly_update as update

HEAD = "b" * 40
VERSION = f"1.0.1-nightly.23.g{HEAD}"
TEAM = "TEAM123456"


def candidate_fixture(base, target, *, team=None):
    """Model the shape of a reviewed receipt with synthetic platform evidence."""
    work = base / f"work-{target}"
    work.mkdir()
    companions = []
    mac = target in update.DARWIN_NATIVE_TARGETS
    for product in update.PRODUCTS:
        bundle = work / update.candidate.native_bundle_name(target, product=product)
        binary = bundle / ("Contents/MacOS" if mac else "bin") / update.candidate.PRODUCT_BINARIES[product]
        binary.parent.mkdir(parents=True)
        binary.write_bytes(product.encode())
        binary.chmod(0o755)
        if product == "venture":
            core = bundle
            host = binary.with_name(update.candidate.COMPANION_BINARY)
            host.write_bytes(b"synthetic host")
            host.chmod(0o755)
            pack = PurePosixPath(update.candidate._inbox_pack_path(target))
            files = [pack / name for name in (
                update.qa.MANIFEST, update.qa.WORKER, *update.qa.GENERATOR_FILES[update.qa.DEFAULT_CHAT_MODEL],
            )]
            files += [pack.parent / name for name in (
                "datasets/native-defaults.json", "datasets/argos_actors.csv",
                *(update.candidate.MODEL_RESOURCES[model] for model in update.candidate.COMPILED_MODELS),
            )]
            for path in files:
                member = bundle / path
                member.parent.mkdir(parents=True, exist_ok=True)
                member.write_bytes(b"synthetic resource")
                member.chmod(0o755 if path == pack / update.qa.WORKER else 0o644)
        else:
            path = work / update.archive_name(product, target, VERSION)
            update.candidate._zip_app(bundle, path, include_root=mac)
            companions.append(path)
    result = base / target
    update.write_candidate(result, core, companions, target, VERSION, HEAD)
    receipt = result / update.receipt_name(target)
    if team is not None and mac:
        value = json.loads(receipt.read_bytes())
        value["notarized_team"] = team
        receipt.write_bytes(update.json_bytes(value))
    return result, update.candidate.sha256(receipt)


class NightlyUpdateTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.output = self.root / "approved"

    def candidates(self, *, team=None):
        folders, approvals = {}, {}
        for target in update.NATIVE_TARGETS:
            folders[target], approvals[target] = candidate_fixture(self.root, target, team=team)
        return folders, approvals

    def test_candidate_receipt_detects_changed_target_and_zip(self):
        target = "x86_64-unknown-linux-gnu"
        directory, digest = candidate_fixture(self.root, target)
        with mock.patch("builtins.print") as show:
            publication.inspect_updates(directory, VERSION, HEAD, target)
            show.assert_called_once_with(f"path={directory}\nsha256={digest}")
        with self.assertRaises(ValueError):
            update.verify_candidate(directory, "aarch64-apple-darwin", VERSION, HEAD)
        package = directory / update.archive_name("bbk", target, VERSION)
        with package.open("ab") as payload:
            payload.write(b"changed")
        with self.assertRaisesRegex(ValueError, "differ from the native receipt"):
            update.verify_candidate(directory, target, VERSION, HEAD)

    def test_ad_hoc_mac_cannot_be_approved(self):
        folders, approvals = self.candidates()
        with self.assertRaisesRegex(ValueError, "notarization"):
            update.prepare(self.output, folders, approvals, VERSION, HEAD, TEAM)
        self.assertFalse(self.output.exists())

    def test_prepare_binds_independent_approval_version_architecture_and_bytes(self):
        folders, approvals = self.candidates(team=TEAM)
        first = next(iter(approvals))
        with self.assertRaisesRegex(ValueError, "unapproved"):
            update.prepare(self.output, folders, approvals | {first: "c" * 64}, VERSION, HEAD, TEAM)
        self.assertFalse(self.output.exists())
        digest, review = update.prepare(self.output, folders, approvals, VERSION, HEAD, TEAM)
        catalog = self.output / "products.json"
        self.assertEqual(update.candidate.sha256(catalog), digest)
        rows = update.approved_rows(self.output, review)
        self.assertEqual(json.loads(catalog.read_bytes()), {"format": 3, "packages": rows})
        self.assertEqual(len(rows), 9)
        for row in rows:
            self.assertIn("venture-update-platform-", row["url"])
            self.assertEqual(update.candidate.sha256(self.output / row["signature"]), row["sha256"])
            self.assertRegex(row["executable_sha256"], r"^[0-9a-f]{64}$")
        with self.assertRaisesRegex(ValueError, "review does not match approval"):
            update.approved_rows(self.output, "f" * 64)

    def test_catalog_release_gate_requires_every_exact_public_target(self):
        folders, approvals = self.candidates(team=TEAM)
        _, review = update.prepare(self.output, folders, approvals, VERSION, HEAD, TEAM)
        with mock.patch.object(publication, "lookup", return_value="release"), \
                mock.patch.object(publication, "check_release", return_value=(False, {})) as assets, \
                mock.patch.object(publication, "verify_tag") as tag:
            tags = publication.verify_published_updates(self.output, review)
        targets = sorted(update.NATIVE_TARGETS)
        self.assertEqual(tags, [update.release_tag(target, VERSION) for target in targets])
        for target, check, ref in zip(targets, assets.call_args_list, tag.call_args_list):
            release = update.release_tag(target, VERSION)
            self.assertEqual(check.args[:3], ("release", release, HEAD))
            expected = {update.receipt_name(target), *(
                update.archive_name(product, target, VERSION) for product in update.PRODUCTS
            )}
            self.assertEqual(check.args[3].keys(), expected)
            self.assertEqual(ref, mock.call(release, HEAD, optional=False))
        with mock.patch.object(publication, "lookup", return_value=None):
            with self.assertRaisesRegex(ValueError, "incomplete public Nightly"):
                publication.verify_published_updates(self.output, review)
