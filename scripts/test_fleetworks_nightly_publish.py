"""Offline contract checks for per-platform Venture releases."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import fleetworks_nightly_publish as publisher


class NightlyRelease(unittest.TestCase):
    sha = "d" * 40
    target = "aarch64-apple-darwin"
    url = f"https://api.github.com/repos/{publisher.REPO}/releases/24"

    def setUp(self):
        self.version = publisher.version(Path("version.txt").read_text().strip(), "52", self.sha)
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.path = self.installer(self.target)
        self.digest = hashlib.sha256(self.path.read_bytes()).hexdigest()
        self.versions = self.root / "versions.json"
        self.metadata = dict(format=1, revision=self.sha, target=self.target, installer_version=self.version,
                             products={product: dict(product_version="1.0.0+product." + "a" * 64,
                                                     build_version="b1." + "b" * 64, installer_version=self.version,
                                                     components={name: dict(fingerprint="c" * 64, source=self.sha,
                                                                            run_id="52", run_attempt=1)
                                                                 for name in components})
                                       for product, components in publisher.VERSION_COMPONENTS.items()})
        self.write_metadata()
        self.tag = f"venture-platform-{self.target}-v{self.version}"
        self.env = dict(GITHUB_EVENT_NAME="push", GITHUB_REPOSITORY=publisher.REPO, GITHUB_RUN_NUMBER="52",
                        GITHUB_REF="refs/heads/nightly", GITHUB_SHA=self.sha)
        self.release = None
        self.actions = []

    def write_metadata(self):
        self.versions.write_text(json.dumps(self.metadata))
        self.versions_digest = hashlib.sha256(self.versions.read_bytes()).hexdigest()

    def installer(self, target):
        path = self.root / f"Venture-{self.version}-{target}.{publisher.TARGETS[target]}"
        path.write_bytes(target.encode())
        return path

    def test_identity_and_single_platform(self):
        self.assertEqual(publisher.version("1.0.0", "52", self.sha), "1.0.1-nightly.52.g" + self.sha)
        for value in ("0", "2.3", "", "abc"):
            with self.assertRaises(ValueError):
                publisher.version("1.0.0", value, self.sha)
        self.path.unlink()
        for target in publisher.TARGETS:
            path = self.installer(target)
            data, file = publisher.inventory(self.root, self.version, self.sha, target)
            self.assertEqual(file, path)
            self.assertEqual((data["format"], data["channel"], data["revision"]), (1, "nightly", self.sha))
            self.assertEqual(data["packages"], [dict(name=path.name, target=target, bytes=len(target),
                                                     sha256=hashlib.sha256(target.encode()).hexdigest())])
            path.unlink()
            with self.assertRaises(ValueError):
                publisher.inventory(self.root, self.version, self.sha, target)

    def test_inventory_hashes_the_final_partial_block(self):
        payload = bytes(range(256)) * 4096 + b"tail"
        self.path.write_bytes(payload)
        data, _ = publisher.inventory(self.root, self.version, self.sha, self.target)
        package = data["packages"][0]
        self.assertEqual(package["bytes"], len(payload))
        self.assertEqual(package["sha256"], hashlib.sha256(payload).hexdigest())
        with self.path.open("r+b") as installer:
            installer.seek(-1, os.SEEK_END)
            installer.write(b"!")
        changed, _ = publisher.inventory(self.root, self.version, self.sha, self.target)
        self.assertNotEqual(changed["packages"][0]["sha256"], package["sha256"])

    def test_native_receipt_is_checked_before_upload(self):
        meta = self.root / f"nightly-{self.target}.json"
        meta.write_text(json.dumps(dict(profile="nightly-suite", channel="nightly", version=self.version,
                                        revision=self.sha, target=self.target, versions_sha256=self.versions_digest, packages={self.path.name: {
                                            "bytes": self.path.stat().st_size, "sha256": self.digest}})))
        with patch("builtins.print") as log:
            publisher.inspect(self.root, self.version, self.sha, self.target)
            log.assert_called_once_with(f"path={self.path}\nsha256={self.digest}"
                                        f"\nversions={self.versions}\nversions_sha256={self.versions_digest}")
        self.versions.write_bytes(b"{}")
        with self.assertRaises(ValueError):
            publisher.inspect(self.root, self.version, self.sha, self.target)
        self.write_metadata()
        self.path.write_bytes(b"corrupt")
        with self.assertRaises(ValueError):
            publisher.inspect(self.root, self.version, self.sha, self.target)

    def read(self, command, **kwargs):
        if command[0] == "git":
            return self.sha
        self.assertEqual(command, ["gh", "api", self.url])
        return json.dumps(self.release)

    def run_gh(self, command, **kwargs):
        def reply(data, status=0):
            return subprocess.CompletedProcess(command, status, data if not status else "", data if status else "")

        if command[1] == "api" and command[2].startswith("repos/"):
            self.assertTrue(command[2].endswith("/tags/" + self.tag))
            if not self.release or self.release["draft"]:
                return reply("HTTP 404", 1)
            return reply(json.dumps({"object": {"type": "commit", "sha": self.sha}}))
        if command[1] == "api":
            self.assertIn("draft=false", command)
            self.assertIn("prerelease=true", command)
            self.assertIn("make_latest=false", command)
            self.assertEqual(len(self.release["assets"]), 3)
            self.release["draft"] = False
            self.actions.append("publish")
            return
        self.assertEqual(command[3], self.tag)
        if command[2] == "view":
            return reply(self.url) if self.release else reply("release not found", 1)
        if command[2] == "create":
            self.assertIsNone(self.release)
            self.actions.append("create")
            self.release = dict(tag_name=self.tag, target_commitish=self.sha, draft=True, prerelease=True, assets=[])
            return
        self.assertEqual(command[2], "upload")
        self.assertNotIn("--clobber", command)
        for file in command[6:]:
            self.actions.append(file.name)
            raw = file.read_bytes()
            if file.name == "suite.json":
                self.assertEqual(json.loads(raw), publisher.inventory(self.root, self.version, self.sha, self.target)[0])
            if file.name == "versions.json":
                self.assertEqual(json.loads(raw), self.metadata)
            self.release["assets"].append(dict(name=file.name, state="uploaded", size=len(raw),
                                               digest="sha256:" + hashlib.sha256(raw).hexdigest()))

    def publish(self):
        with patch.dict(os.environ, self.env), patch("subprocess.check_output", side_effect=self.read), \
                patch("subprocess.run", side_effect=self.run_gh):
            publisher.publish(self.root, self.version, self.sha, self.target, self.digest, self.versions_digest)

    def test_retry_is_idempotent_and_repairs_partial_draft(self):
        self.publish()
        self.assertEqual(self.actions, ["create", "suite.json", self.path.name, "versions.json", "publish"])
        self.actions.clear()
        self.publish()
        self.assertFalse(self.actions)
        self.release["draft"] = True
        self.release["assets"].pop()
        self.publish()
        self.assertEqual(self.actions, ["versions.json", "publish"])

    def test_reject_untrusted_build_or_mixed_bytes(self):
        for key, value in (("GITHUB_EVENT_NAME", "pull_request"), ("GITHUB_REPOSITORY", "other/repo"),
                           ("GITHUB_REF", "refs/heads/main"), ("GITHUB_RUN_NUMBER", "53"), ("GITHUB_SHA", "b" * 40)):
            with patch.dict(self.env, {key: value}), self.assertRaises(ValueError):
                self.publish()
        self.path.write_bytes(b"changed")
        with self.assertRaises(ValueError):
            self.publish()
        self.installer(self.target)
        self.installer("x86_64-apple-darwin")
        with self.assertRaises(ValueError):
            self.publish()
        self.assertFalse(self.actions)

    def test_manifest_contract_and_digest_fail_closed(self):
        self.versions.write_bytes(b'{}')
        with self.assertRaises(ValueError):
            self.publish()
        self.write_metadata()
        for key, value in (("format", True), ("revision", "a" * 40), ("target", "x86_64-apple-darwin"),
                           ("installer_version", "1.0.1-nightly.53.g" + self.sha)):
            with patch.dict(self.metadata, {key: value}):
                self.write_metadata()
                with self.assertRaises(ValueError):
                    self.publish()
        with patch.dict(self.metadata["products"]["bbk"], {"build_version": "not-a-version"}):
            self.write_metadata()
            with self.assertRaises(ValueError):
                self.publish()
        self.write_metadata()
        self.versions.unlink()
        with self.assertRaises(ValueError):
            self.publish()
        self.assertFalse(self.actions)

    def test_never_replace_mismatched_assets_or_complete_incomplete_public_release(self):
        self.publish()
        self.actions.clear()
        with patch.dict(self.release, {"target_commitish": "b" * 40}), self.assertRaises(ValueError):
            self.publish()
        for draft in (True, False):
            self.release["draft"] = draft
            for asset in self.release["assets"]:
                with patch.dict(asset, {"digest": "wrong"}), self.assertRaises(ValueError):
                    self.publish()
        self.release["assets"].pop()
        with self.assertRaises(ValueError):
            self.publish()
        self.assertFalse(self.actions)

    def test_workflow_publishers_depend_on_only_one_read_only_build(self):
        workflows = Path(__file__).resolve().parents[1] / ".github/workflows"
        build = (workflows / "venture-nightly-build.yml").read_text()
        self.assertIn("contents: read", build)
        self.assertIn("steps.inspect.outputs.versions_sha256", build)
        self.assertIn("steps.inspect.outputs.versions }}", build)
        self.assertNotIn("contents: write", build)
        self.assertNotIn("GH_TOKEN", build)
        parent = (workflows / "venture-nightly.yml").read_text()
        for job, target in zip(("apple", "intel", "linux"), publisher.TARGETS):
            block = parent.split(f"  publish_{job}:\n")[1].split("\n  build_")[0]
            self.assertIn(f"name: Publish / {target}\n    needs: build_{job}\n", block)
            self.assertIn("github.event_name == 'push'", block)
            self.assertIn("github.ref == 'refs/heads/nightly'", block)
            self.assertIn(f"needs.build_{job}.outputs.artifact-id", block)
            self.assertIn(f"needs.build_{job}.outputs.sha256", block)
            self.assertIn(f"needs.build_{job}.outputs.versions-sha256", block)
            self.assertIn('"$VERSIONS_SHA256" =~ ^[0-9a-f]{64}$', block)
            self.assertNotIn("pattern:", block)

    def test_refresh_follows_each_successful_publisher_independently(self):
        workflows = Path(__file__).resolve().parents[1] / ".github/workflows"
        parent = (workflows / "venture-nightly.yml").read_text()
        for job in ("linux", "apple", "intel"):
            self.assertIn(f"  refresh_{job}:\n    needs: publish_{job}\n    permissions: {{}}\n"
                          "    uses: ./.github/workflows/notify-venture-downloads.yml", parent)
        notify = (workflows / "notify-venture-downloads.yml").read_text()
        self.assertIn("github.event_name == 'push'", notify)
        self.assertIn("github.ref == 'refs/heads/nightly'", notify)
        self.assertIn("gh workflow run distribute.yml --repo xxxcess/noziro --ref master -f redeploy=false", notify)
        self.assertNotIn("actions/checkout", notify)
        self.assertEqual(parent.count("NOZIRO_DISPATCH_TOKEN: ${{ secrets.NOZIRO_DISPATCH_TOKEN }}"), 3)
        self.assertNotIn("secrets: inherit", parent)
        self.assertIn("permissions: {}", notify)
        self.assertIn("continue-on-error: true", notify)
