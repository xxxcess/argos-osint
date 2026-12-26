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

    def use_fixture(self):
        self.enterContext(mock.patch.object(suite, "stage_workstation", self.fixture_workstation))
        self.metadata = {"format": 1, "target": LINUX, "revision": HEAD,
                         "installer_version": VERSION, "products": {
                             name: {"product_version": "1.0.0+product." + "a" * 64,
                                    "build_version": "b1." + "b" * 64,
                                    "installer_version": VERSION, "components": {}}
                             for name in suite.versions.PRODUCTS}}
        self.enterContext(mock.patch.object(suite.versions, "manifest", side_effect=lambda target, *a, **k:
                                            {**self.metadata, "target": target}))
        self.verify_pack = self.enterContext(mock.patch.object(suite.candidate, "_validate_extracted_inbox_pack"))

    def fixture_workstation(self, bundle, target, revision, pack_dir):
        self.assertEqual(revision, HEAD)
        base = bundle / ("bin" if target == LINUX else "Contents/MacOS")
        host = base / suite.candidate.COMPANION_BINARY
        host.write_bytes(b"host")
        host.chmod(0o755)
        pack = bundle / suite.candidate._inbox_pack_path(target)
        for path in ("datasets/native-defaults.json", "datasets/argos_actors.csv",
                     *[suite.candidate.MODEL_RESOURCES[m] for m in suite.candidate.COMPILED_MODELS]):
            file = pack.parent / path
            file.parent.mkdir(exist_ok=True, parents=True)
            file.write_bytes(b"fixture")
        qa = suite.candidate.qa_pack
        library = "lib/libtorch" + qa.TARGETS[target][2]
        for path in (*qa.EXECUTABLES, qa.MANIFEST, *qa.MODEL, *qa.GENERATOR_FILES["gpt2-small"],
                     library, "licenses/torch-LICENSE"):
            file = pack / path
            file.parent.mkdir(exist_ok=True, parents=True)
            file.write_bytes(b"fixture")
            file.chmod(0o700 if path in qa.EXECUTABLES else 0o600)
        return [], {
            "relative_path": pack.relative_to(bundle).as_posix(),
            "manifest_sha256": suite.candidate.sha256(pack / qa.MANIFEST),
            "model_target": "gpt2-small", "archive_sha256": "d" * 64,
        }

    def test_stage_workstation_uses_native_paths_and_locked_companion(self):
        candidate = suite.candidate
        for target in (LINUX, *suite.DARWIN_NATIVE_TARGETS):
            bundle = self.base / target
            binary_dir = bundle / ("bin" if target == LINUX else "Contents/MacOS")
            binary_dir.mkdir(parents=True)
            source = Path(__file__)
            pins = candidate._read_dataset_pins()
            with mock.patch.object(candidate, "_inbox_pack_receipt", return_value={}), \
                    mock.patch.object(candidate, "_run_cargo") as build, \
                    mock.patch.object(candidate, "cargo_executable", return_value=source), \
                    mock.patch.object(candidate, "_strip_debug_symbols"), \
                    mock.patch.object(candidate, "inspect_native_binary", return_value=[]), \
                    mock.patch.object(candidate, "_bundle_default_datasets") as datasets, \
                    mock.patch.object(candidate, "_bundle_inbox_pack", return_value={}) as install, \
                    mock.patch.object(candidate, "COMPILED_MODELS", {"dense": source, "vigil": source}), \
                    mock.patch.object(suite, "sign_nightly") as sign:
                suite.stage_workstation(bundle, target, HEAD, self.base)
                command = build.call_args.args[0]
                for option in ("--release", "--locked", candidate.COMPANION_BINARY):
                    self.assertIn(option, command)
                host = binary_dir / candidate.COMPANION_BINARY
                self.assertTrue(os.access(host, os.X_OK))
                if target != LINUX:
                    sign.assert_called_once_with(host)
                resources = (bundle / candidate._inbox_pack_path(target)).parent
                datasets.assert_called_once_with(resources, pins)
                for key in ("dense", "vigil"):
                    self.assertEqual((resources / candidate.MODEL_RESOURCES[key]).read_bytes(), source.read_bytes())
                archive = self.base / f"Fleetworks-Inbox-QA-Pack-{target}.tar.gz"
                install.assert_called_once_with(bundle, archive, {}, target)

    def test_reject_missing_and_wrong_target_pack_before_build(self):
        with mock.patch.object(suite.candidate, "_run_cargo") as build:
            with self.assertRaises(FileNotFoundError):
                suite.stage_workstation(self.base, LINUX, HEAD, self.base)
            (self.base / f"Fleetworks-Inbox-QA-Pack-{LINUX}.tar.gz").write_bytes(b"wrong")
            (self.base / "digests.json").write_text('{"target":"aarch64-apple-darwin"}')
            with self.assertRaisesRegex(ValueError, "exact native revision"):
                suite.stage_workstation(self.base, LINUX, HEAD, self.base)
            build.assert_not_called()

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

    def check_workstation_manifest(self, bundle, target):
        candidate = suite.candidate
        path = bundle / candidate.embedded_manifest_path(target)
        manifest = json.loads(path.read_bytes())
        self.assertEqual(manifest["format"], candidate.NATIVE_FORMAT)
        self.assertEqual((manifest["target"], manifest["version"], manifest["revision"]), (target, VERSION, HEAD))
        pack = manifest["inbox_qa_pack"]
        self.assertEqual(pack["relative_path"], candidate._inbox_pack_path(target))
        self.assertEqual(manifest["files"][pack["relative_path"] + "/manifest.json"], pack["manifest_sha256"])
        self.assertEqual(manifest["companion"]["sha256"], manifest["files"][manifest["companion"]["relative_path"]])
        for name, expected in manifest["files"].items():
            self.assertEqual(candidate.sha256(bundle / name), expected)

    def test_manifest_hashes_only_final_inputs_but_rejects_links_anywhere(self):
        for target in suite.NATIVE_TARGETS:
            with self.subTest(target=target):
                bundle = self.base / target
                directory = bundle / ("bin" if target == LINUX else "Contents/MacOS")
                directory.mkdir(parents=True)
                launcher = directory / suite.candidate.NATIVE_BINARY
                launcher.write_bytes(b"not signed yet")
                libraries, pack = self.fixture_workstation(bundle, target, HEAD, self.base)
                with mock.patch.object(suite.candidate, "sha256", wraps=suite.candidate.sha256) as digest:
                    suite.write_workstation_manifest(bundle, target, VERSION, HEAD, pack, libraries)
                self.check_workstation_manifest(bundle, target)
                name = launcher.relative_to(bundle).as_posix()
                manifest = json.loads((bundle / suite.candidate.embedded_manifest_path(target)).read_bytes())
                self.assertNotIn(name, manifest["files"])
                self.assertCountEqual(digest.call_args_list, [mock.call(bundle / key) for key in manifest["files"]])
                full = suite.products.inventory(bundle, "venture", VERSION)
                self.assertEqual(full[name]["sha256"], suite.candidate.sha256(launcher))
                launcher.unlink()
                launcher.symlink_to(directory / suite.candidate.COMPANION_BINARY)
                with self.assertRaisesRegex(ValueError, "Unsupported bundle member"):
                    suite.write_workstation_manifest(bundle, target, VERSION, HEAD, pack, libraries)

    @unittest.skipUnless(platform.system() == "Linux" and platform.machine() == "x86_64"
                         and shutil.which("strip") and shutil.which("readelf"), "Linux x86_64 ELF tools")
    def test_zipapp_install_reinstall_and_integrity(self):
        self.use_fixture()
        updates = self.base / "updates"
        with mock.patch.object(suite, "compile_product", side_effect=self.compile):
            receipt = suite.package(self.output, LINUX, VERSION, HEAD, pack_dir=self.base, update_candidates=updates)
        run = self.output / f"Venture-{VERSION}-{LINUX}.run"
        self.assertEqual(suite.candidate.sha256(run), receipt["packages"][run.name]["sha256"])
        self.assertEqual(len(list(self.output.iterdir())), 3)
        self.assertEqual(suite.candidate.sha256(self.output / "versions.json"), receipt["versions_sha256"])
        self.assertEqual(json.loads((self.output / "versions.json").read_text()), self.metadata)
        rows, _ = suite.update.verify_candidate(updates, LINUX, VERSION, HEAD, exact=True)
        self.assertEqual([row["product"] for row in rows], list(suite.update.PRODUCTS))
        for row in rows:
            self.assertIn(f"venture-update-platform-{LINUX}-v{VERSION}", row["url"])
        with zipfile.ZipFile(updates / rows[0]["signature"]) as core:
            embedded = json.loads(core.read("share/fleetworks/versions.json"))
            self.assertEqual(embedded["products"], {p: self.metadata["products"][p] for p in ("venture", "workstation")})
            self.assertEqual(core.getinfo(suite.installer.HOST).compress_type, zipfile.ZIP_DEFLATED)
            self.assertEqual(core.read(suite.installer.HOST), b"host")
            self.assertIn(suite.installer.PACK + "bin/fleetworks-assistant-bert", core.namelist())
            self.assertEqual(hashlib.sha256(core.read(suite.installer.NATIVE_MANIFEST)).hexdigest(),
                             receipt["files"][suite.installer.NATIVE_MANIFEST]["sha256"])
            for row in rows[1:]:
                name = row["signature"]
                entry = core.getinfo("share/fleetworks/catalog/" + name)
                self.assertEqual(entry.compress_type, zipfile.ZIP_STORED)
                self.assertEqual(core.read(entry), (updates / name).read_bytes())
                with zipfile.ZipFile(updates / name) as companion:
                    embedded = json.loads(companion.read("share/fleetworks/versions.json"))
                    self.assertEqual(embedded["products"], {row["product"]: self.metadata["products"][row["product"]]})
        data = self.base / "Data Directory"
        current = data / "Fleetworks/applications/venture/current"
        if os.geteuid() != 0:
            subprocess.run([sys.executable, "-I", run, "--install"], check=True, env=dict(os.environ, XDG_DATA_HOME=str(data)))
        with mock.patch("os.geteuid", return_value=1000):
            suite.installer.install(run, data)
            self.check_workstation_manifest(current, LINUX)
            self.verify_pack.assert_called_once()
            for name in suite.installer.WORKERS | {suite.installer.HOST}:
                self.assertTrue(os.access(current / name, os.X_OK))
            for name in (suite.installer.PACK + "manifest.json", suite.installer.RESOURCES + "datasets/argos_actors.csv"):
                self.assertFalse(os.access(current / name, os.X_OK))
            files = set(receipt["files"])
            with self.assertRaisesRegex(ValueError, "Incomplete"):
                suite.installer.workstation_files(files - {suite.installer.HOST})
            with self.assertRaisesRegex(ValueError, "Incomplete"):
                suite.installer.workstation_files(files - {suite.installer.NATIVE_MANIFEST})
            for name in ("../escape", "bin/unexpected", "model/../escape", "lib/../../escape.so"):
                bad = suite.installer.PACK + name
                self.assertNotIn(bad, suite.installer.workstation_files(files | {bad}))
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

    @unittest.skipUnless(platform.system() == "Linux" and platform.machine() == "x86_64"
                         and shutil.which("strip") and shutil.which("readelf"), "Linux x86_64 ELF tools")
    def test_update_candidate_failure_preserves_verified_bootstrap(self):
        self.use_fixture()
        updates = self.base / "updates"
        with mock.patch.object(suite, "compile_product", side_effect=self.compile), \
                mock.patch.object(suite.update, "write_candidate", side_effect=OSError("staging failed")):
            with self.assertRaisesRegex(OSError, "staging failed"):
                suite.package(
                    self.output, LINUX, VERSION, HEAD, pack_dir=self.base, update_candidates=updates,
                )
        installer = self.output / f"Venture-{VERSION}-{LINUX}.run"
        receipt = json.loads((self.output / f"nightly-{LINUX}.json").read_text())
        self.assertEqual(suite.candidate.sha256(installer), receipt["packages"][installer.name]["sha256"])
        self.assertFalse(updates.exists())

    def test_mac_sign_after_staging_and_before_hashing(self):
        self.use_fixture()
        for target in suite.DARWIN_NATIVE_TARGETS:
            output = self.base / target
            updates = self.base / f"{target}-updates"
            signed = []

            def mac_command(command, **kwargs):
                if command[:2] == ["codesign", "--force"]:
                    self.assertEqual(command[2:5], ["--sign", "-", "--timestamp=none"])
                    app = command[-1]
                    if app.name == "nightly_verify":
                        signed.append(app.name)
                        return
                    binary, = (p for p in (app / "Contents/MacOS").iterdir() if p.name != suite.candidate.COMPANION_BINARY)
                    binary.write_bytes(b"synthetic signed executable " + app.name.encode())
                    signed.append(app.name)
                    if app.name == "Venture.app":
                        self.assertEqual(len(list((app / "Contents/Resources/catalog").glob("*.zip"))), 2)
                        self.assertFalse((app / "Contents/MacOS/nightly_verify").exists())
                        self.check_workstation_manifest(app, target)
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
                receipt = suite.package(output, target, VERSION, HEAD, pack_dir=self.base,
                                        update_candidates=updates)
            self.assertEqual(signed, ["BBK.app", "Vigil.app", "nightly_verify", "Venture.app"])
            self.assertIn(f"Venture-{VERSION}-{target}.dmg", receipt["packages"])
            self.assertIn("ad hoc", receipt["warning"])
            self.assertIsNone(receipt["notarized_team"])
            packages, _ = suite.update.verify_candidate(updates, target, VERSION, HEAD, exact=True)
            self.assertEqual([row["product"] for row in packages], list(suite.update.PRODUCTS))
            with zipfile.ZipFile(updates / packages[0]["signature"]) as core:
                for row in packages[1:]:
                    name = row["signature"]
                    entry = core.getinfo("Venture.app/Contents/Resources/catalog/" + name)
                    self.assertEqual(entry.compress_type, zipfile.ZIP_STORED)
                    self.assertEqual(core.read(entry), (updates / name).read_bytes())
            with self.assertRaisesRegex(ValueError, "notarization"):
                suite.update.verify_candidate(updates, target, VERSION, HEAD, team="A1B2C3D4E5")
