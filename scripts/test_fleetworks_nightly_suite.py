"""Nightly-only packaging contracts. No Cargo, signing credentials or remote access."""

import hashlib
import io
import json
import os
from pathlib import Path
import platform
import plistlib
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock
import zipfile

import fleetworks_nightly_suite as suite

HEAD = "a" * 40
VERSION = f"1.0.1-nightly.17.g{HEAD}"
LINUX = "x86_64-unknown-linux-gnu"


class NightlySuiteTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.base = Path(folder.name)
        self.output = self.base / "out"

    def test_forbid_stable_preview_and_unmatched_source(self):
        for version in ("1.0.1", "1.0.1-preview", VERSION.replace("nightly", "dev"),
                        VERSION.replace(".17.", ".0."), VERSION[:-1] + "b"):
            with self.subTest(version=version), self.assertRaises(ValueError):
                suite.package(self.output, LINUX, version, HEAD)
        self.assertFalse(self.output.exists())

    def test_compile_venture_only_with_pinned_catalog(self):
        catalog = self.base / "products.json"
        catalog.write_text("{}")
        with mock.patch.dict(os.environ, FLEETWORKS_BUNDLED_CATALOG="/stale"), \
                mock.patch.object(subprocess, "check_output") as listing, \
                mock.patch.object(suite.candidate, "_run_cargo") as build, \
                mock.patch.object(suite.candidate, "cargo_executable"):
            for product, name in suite.products.PRODUCTS.items():
                listing.return_value = f"{name} v1.0.0\n"
                suite.compile_product(product, LINUX, VERSION, HEAD, catalog if product == "venture" else None)
                command = build.call_args.args[0]
                self.assertIn("--release", command)
                self.assertIn("--locked", command)
                self.assertIn(name, command)
                env = build.call_args.kwargs["environment"]
                self.assertEqual(env["FLEETWORKS_PACK_REVISION"], HEAD)
                self.assertEqual(env["FLEETWORKS_PACK_VERSION"], VERSION)
                self.assertEqual(env["FLEETWORKS_CHANNEL"], "nightly")
                self.assertEqual(env.get("FLEETWORKS_BUNDLED_CATALOG"),
                                 str(catalog.resolve()) if product == "venture" else None)

    def compile(self, product, target, version, revision, catalog=None):
        if product in ("venture", "nightly_verify"):
            self.assertTrue(catalog.is_absolute())
            self.catalog = json.loads(catalog.read_bytes())
            self.digest = suite.candidate.sha256(catalog)
        else:
            self.assertIsNone(catalog)
        return Path("/usr/bin/true") if target == LINUX else Path(__file__)

    def check_archives(self, receipt, read):
        self.assertEqual(receipt["catalog_sha256"], self.digest)
        self.assertEqual(self.catalog, {"format": 3, "packages": receipt["bundled"]})
        self.assertEqual([item["product"] for item in receipt["bundled"]], ["bbk", "vigil"])
        for item in receipt["bundled"]:
            name, product = item["signature"], item["product"]
            self.assertEqual(item["revision"], HEAD)
            self.assertEqual(item["version"], VERSION)
            self.assertEqual(item["rollout"], "active")
            self.assertEqual(item["channel"], "nightly")
            data = read(name)
            self.assertEqual(item["bytes"], len(data))
            self.assertEqual(hashlib.sha256(data).hexdigest(), item["sha256"])
            with zipfile.ZipFile(io.BytesIO(data)) as archive:
                binary = suite.products.PRODUCTS[product]
                if item["os"] == "macos":
                    binary = suite.candidate.PRODUCT_NAMES[product] + ".app/Contents/MacOS/" + binary
                else:
                    binary = "bin/" + binary
                self.assertEqual(hashlib.sha256(archive.read(binary)).hexdigest(), item["executable_sha256"])
                self.assertEqual(sum(i.file_size for i in archive.infolist()), item["unpacked_bytes"])

    @unittest.skipUnless(platform.system() == "Linux" and platform.machine() == "x86_64"
                         and shutil.which("strip") and shutil.which("readelf"), "Linux x86_64 ELF tools")
    def test_zipapp_install_reinstall_and_integrity(self):
        with mock.patch.object(suite, "compile_product", side_effect=self.compile):
            receipt = suite.package(self.output, LINUX, VERSION, HEAD)
        run = self.output / f"Venture-{VERSION}-{LINUX}.run"
        self.assertEqual(suite.candidate.sha256(run), receipt["packages"][run.name]["sha256"])
        self.assertEqual(len(list(self.output.iterdir())), 2)
        data = self.base / "Data Directory"
        current = data / "Fleetworks/applications/venture/current"
        if os.geteuid() != 0:
            subprocess.run([sys.executable, "-I", run, "--install"], check=True, env=dict(os.environ, XDG_DATA_HOME=str(data)))
        with mock.patch("os.geteuid", return_value=1000):
            suite.installer.install(run, data)
            self.check_archives(receipt, lambda name: (current / "share/fleetworks/catalog" / name).read_bytes())
            first = Path("share/fleetworks/catalog") / self.catalog["packages"][0]["signature"]
            (current / first).write_bytes(b"bad")
            with self.assertRaisesRegex(OSError, "damaged"):
                suite.installer.install(run, data)
            bad = self.base / "bad.run"
            with zipfile.ZipFile(run) as source, zipfile.ZipFile(bad, "w") as output:
                for name in source.namelist():
                    output.writestr(name, b"bad" if name == str(first) else source.read(name))
            with self.assertRaisesRegex(ValueError, "file size"):
                suite.installer.install(bad, data)

    def test_mac_sign_after_staging_and_before_hashing(self):
        for target in suite.DARWIN_NATIVE_TARGETS:
            output = self.base / target
            signed = []

            def mac_command(command, **kwargs):
                if command[:2] == ["codesign", "--force"]:
                    self.assertEqual(command[2:5], ["--sign", "-", "--timestamp=none"])
                    app = command[-1]
                    if app.name == "nightly_verify":
                        signed.append(app.name)
                        return
                    binary, = (app / "Contents/MacOS").iterdir()
                    binary.write_bytes(b"synthetic signed executable " + app.name.encode())
                    signed.append(app.name)
                    if app.name == "Venture.app":
                        self.assertEqual(len(list((app / "Contents/Resources/catalog").glob("*.zip"))), 2)
                        self.assertFalse((app / "Contents/MacOS/nightly_verify").exists())
                elif command[:2] == ["hdiutil", "create"]:
                    command[-1].write_bytes(b"image")
                elif command[:2] == ["hdiutil", "attach"]:
                    mount = command[-2]
                    shutil.copytree(mount.parent / "image/Venture.app", mount / "Venture.app")
                elif command[:2] == ["hdiutil", "detach"]:
                    app = command[-1] / "Venture.app"
                    self.check_archives({"catalog_sha256": self.digest, "bundled": self.catalog["packages"]},
                                        lambda name: (app / "Contents/Resources/catalog" / name).read_bytes())
                    info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
                    self.assertEqual(info["CFBundleShortVersionString"], "1.0.1")

            with mock.patch.object(suite, "compile_product", side_effect=self.compile), \
                    mock.patch.object(suite.candidate, "_strip_debug_symbols"), \
                    mock.patch.object(suite.candidate, "inspect_native_binary", return_value=[]), \
                    mock.patch.object(suite.subprocess, "run", side_effect=mac_command):
                receipt = suite.package(output, target, VERSION, HEAD)
            self.assertEqual(signed, ["BBK.app", "Vigil.app", "nightly_verify", "Venture.app"])
            self.assertIn(f"Venture-{VERSION}-{target}.dmg", receipt["packages"])
            self.assertIn("ad hoc", receipt["warning"])
            self.assertIsNone(receipt["notarized_team"])
