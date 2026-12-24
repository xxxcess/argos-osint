"""Offline contracts for the native candidate packages."""

import errno
import hashlib
import io
import json
import os
import plistlib
import struct
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import unittest
import zipfile
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

import fleetworks_qa_pack as qa_pack
import fleetworks_packs
from fleetworks_candidate import (
    COMPANION_BINARY, COMPANION_PACKAGE, MAX_NATIVE_ARCHIVE_BYTES, MAX_NATIVE_UNPACKED_BYTES,
    DATASET_LIMITS, DATASET_PINS, LEGACY_DATASET_LIMITS, LEGACY_NATIVE_FORMAT, MODEL_RESOURCES, NATIVE_APP, NATIVE_BINARY, NATIVE_FORMAT,
    NATIVE_MANIFEST, COMPILED_MODELS,
)
from fleetworks_candidate import _json_bytes, _validated_dataset_pins, _verify_bundled_datasets
from fleetworks_candidate import main, native_main, open_native, _run_cargo, apple_versions, cargo_companion_command, cargo_executable, cargo_native_command
from fleetworks_candidate import artifact_version, checksum_line, elf_architecture, extract_native, linux_runtime_preflight, native_output, package_native, sha256, verify_engine_free, verify_native_set
from fleetworks_platform import PlatformInfo


def fixture_datasets(test):
    root = test.root / "datasets"
    root.mkdir()
    revision = "d" * 40
    pins = {"schema": 2, "revision": revision, "datasets": {}}
    for kind, (filename, origin, _) in DATASET_LIMITS.items():
        source = root / filename
        source.write_text(f"id,kind\nfixture,{kind}\n", encoding="utf-8")
        pins["datasets"][kind] = {
            "filename": filename, "size_bytes": source.stat().st_size, "sha256": sha256(source),
            "download_url": f"{origin}/{revision}/datasets/{filename}",
        }
    (root / DATASET_PINS).write_text(json.dumps(pins), encoding="utf-8")
    configured = mock.patch("fleetworks_candidate.DATASET_ROOT", root)
    configured.start()
    test.addCleanup(configured.stop)
    return root, pins


def fixture_inbox_pack(test, target, *, run_attempt=None, worker=None, revision="1" * 40):
    model = "gpt2-small"
    root = test.root / f"inbox pack fixture {target}"
    worker = worker or test.binary
    model_dir = root / "model"
    generator = model_dir / "generator"
    generator.mkdir(parents=True)
    pinned = {}
    for name in qa_pack.GENERATOR_FILES[model]:
        payload = name.encode()
        (generator / Path(name).name).write_bytes(payload)
        pinned[name] = len(payload), hashlib.sha256(payload).hexdigest()
    configured = mock.patch.dict(qa_pack.GENERATOR_FILES, {model: pinned})
    configured.start()
    test.addCleanup(configured.stop)
    libraries = []
    for name in ("libtorch_cpu", "libc10"):
        library = root / (name + qa_pack.TARGETS[target][2])
        library.write_bytes(worker.read_bytes())
        libraries.append(library)
    archive = root / "inbox-pack.tar.gz"
    receipt = qa_pack.build(SimpleNamespace(
        model=model_dir, worker=worker, listener=None, lib=libraries, license=[],
        output=archive, target=target, chat_model=model,
    ))
    receipt["source_sha"] = revision
    if run_attempt is not None:
        receipt["run_attempt"] = run_attempt
    digests = root / "digests.json"
    digests.write_text(json.dumps(receipt), encoding="utf-8")
    return archive, digests, receipt


class NativeDatasetTests(unittest.TestCase):
    def test_legacy_dataset_archive_requires_both_exact_pins(self):
        revision = "d" * 40
        resources = "Fleetworks.app/Contents/Resources"
        datasets = {
            kind: {
                "filename": filename,
                "size_bytes": 10,
                "sha256": "a" * 64,
                "download_url": f"{origin}/{revision}/datasets/{filename}",
            }
            for kind, (filename, origin, _) in LEGACY_DATASET_LIMITS.items()
        }
        pins = {"schema": 1, "revision": revision, "datasets": datasets}
        files = {
            f"{resources}/datasets/{pin['filename']}": pin["sha256"]
            for pin in datasets.values()
        }
        sizes = {name: 10 for name in files}
        receipt = _json_bytes(pins)
        receipt_path = f"{resources}/datasets/{DATASET_PINS}"
        files[receipt_path] = hashlib.sha256(receipt).hexdigest()
        sizes[receipt_path] = len(receipt)
        manifest = {"format": NATIVE_FORMAT, "default_datasets": pins, "files": files}
        _verify_bundled_datasets(manifest, resources, sizes)
        with self.assertRaises(ValueError):
            _validated_dataset_pins(pins)
        del sizes[f"{resources}/datasets/{datasets['classifier_training']['filename']}"]
        with self.assertRaises(ValueError):
            _verify_bundled_datasets(manifest, resources, sizes)


class NativeAppTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        # macOS temporary paths may use /var -> /private/var. Match the
        # packager's canonical destination so fault injection hits replacement.
        self.root = Path(scratch.name).resolve()
        self.datasets, self.dataset_pins = fixture_datasets(self)
        self.binary = self.root / "cargo output with spaces" / NATIVE_BINARY
        self.binary.parent.mkdir()
        self.binary.write_bytes(struct.pack("<8I", 0xFEEDFACF, 0x01000007, 3, 2, 0, 0, 0, 0) + b"native fixture")
        self.binary.chmod(0o755)
        self.resources = self.root / "resources"
        self.resources.mkdir()
        with (self.resources / "Info.plist").open("wb") as output:
            plistlib.dump({
                "CFBundleIdentifier": "dev.fleetworks.desktop",
                "CFBundleIconFile": "Fixture.icns",
                "LSMinimumSystemVersion": "13.0",
            }, output)
        (self.resources / "Fixture.icns").write_bytes(b"declared Mac app icon")
        (self.resources / "fixture.svg").write_text('<svg xmlns="http://www.w3.org/2000/svg"/>')
        self.destination = self.root / "review app output"
        self.commands = []

    def command_runner(self, command, **_kwargs):
        self.commands.append(command)
        if command[:2] == ["strip", "-S"]:
            return subprocess.CompletedProcess(command, 0, "", "")
        self.assertEqual(command[:2], ["otool", "-L"])
        return subprocess.CompletedProcess(command, 0, f"{command[2]}:\n\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0)\n", "")

    def pack(self, **overrides):
        arguments = dict(version="0.2.1", target="x86_64-apple-darwin", revision="1" * 40,
                         profile="debug", rune_revision="2" * 40, toolchain="1.95.0", dirty=True,
                         run_id="123", attempt="2", workflow="fixture", runner=self.command_runner)
        arguments.update(overrides)
        return package_native(self.destination, self.binary, self.resources, **arguments)

    def test_retired_terminal_archive_commands_are_not_supported(self):
        for command in ("pack", "verify"):
            with self.subTest(command=command), mock.patch.object(sys, "argv", ["fleetworks_candidate.py", command]), \
                 mock.patch("sys.stderr"), self.assertRaises(SystemExit) as exited:
                main()
            self.assertEqual(exited.exception.code, 2)

    def test_packages_complete_app_with_numeric_versions_and_honest_manifest(self):
        result = self.pack(archive=True)
        app = Path(result["app"])
        self.assertTrue((app / "Contents/MacOS" / NATIVE_BINARY).is_file())
        self.assertTrue(os.access(app / "Contents/MacOS" / NATIVE_BINARY, os.X_OK))
        icon = "Contents/Resources/Fixture.icns"
        self.assertEqual((app / icon).read_bytes(), (self.resources / "Fixture.icns").read_bytes())
        self.assertFalse((app / "Contents/Resources/fixture.svg").exists())
        with (app / "Contents/Info.plist").open("rb") as source:
            plist = plistlib.load(source)
        self.assertEqual(plist["CFBundleVersion"], "1.2.1")
        self.assertEqual(plist["CFBundleShortVersionString"], "0.2.1")
        self.assertEqual(plist["LSMinimumSystemVersion"], "13.0")
        self.assertEqual(plist["CFBundleExecutable"], NATIVE_BINARY)
        manifest = json.loads(Path(result["manifest"]).read_text())
        self.assertEqual(manifest["format"], NATIVE_FORMAT)
        self.assertIn(icon, manifest["files"])
        self.assertNotIn("Contents/Resources/fixture.svg", manifest["files"])
        self.assertEqual(manifest["default_datasets"], self.dataset_pins)
        for pin in self.dataset_pins["datasets"].values():
            relative = "Contents/Resources/datasets/" + pin["filename"]
            self.assertEqual((app / relative).read_bytes(), (self.datasets / pin["filename"]).read_bytes())
            self.assertEqual(manifest["files"][relative], pin["sha256"])
        self.assertTrue(manifest["dirty"])
        self.assertEqual(manifest["revision"], "1" * 40)
        self.assertEqual(manifest["rune_revision"], "2" * 40)
        self.assertEqual(manifest["verification"]["gui_launch"], "not_run")
        self.assertEqual(manifest["verification"]["minimum_os"], "not_tested")
        self.assertEqual(manifest["signing"]["status"], "unsigned-review")
        archive = Path(result["archive"])
        self.assertEqual(archive.name, "Fleetworks-0.2.1-111111111111-123.2-x86_64-apple-darwin.zip")
        self.assertEqual(archive.with_suffix(".zip.sha256").read_text(), checksum_line(archive, result["sha256"]))
        with zipfile.ZipFile(archive) as zipped:
            self.assertTrue(all(name == NATIVE_APP + "/" or name.startswith(NATIVE_APP + "/") for name in zipped.namelist()))
            executable = zipped.getinfo(NATIVE_APP + "/Contents/MacOS/" + NATIVE_BINARY)
            self.assertEqual((executable.external_attr >> 16) & 0o777, 0o755)
        self.assertEqual([cmd[:2] for cmd in self.commands], [["otool", "-L"], ["strip", "-S"]])

    def test_rejects_wrong_architecture_missing_icon_and_symlink_inputs(self):
        with self.assertRaisesRegex(ValueError, "wrong architecture"):
            self.pack(target="aarch64-apple-darwin")
        self.assertFalse(self.destination.exists())
        plist_path = self.resources / "Info.plist"
        with plist_path.open("rb") as source:
            plist = plistlib.load(source)
        plist["CFBundleIconFile"] = "missing.icns"
        with plist_path.open("wb") as output:
            plistlib.dump(plist, output)
        with self.assertRaisesRegex(ValueError, "icon is missing"):
            self.pack()
        plist.pop("CFBundleIconFile")
        with plist_path.open("wb") as output:
            plistlib.dump(plist, output)
        linked = self.resources / "outside.svg"
        linked.symlink_to(self.binary)
        with self.assertRaisesRegex(ValueError, "symlinks"):
            self.pack()

    def test_failed_package_keeps_last_good_app_and_manifest(self):
        original = self.pack()
        old_app_bytes = (Path(original["app"]) / "Contents/MacOS" / NATIVE_BINARY).read_bytes()
        old_manifest = Path(original["manifest"]).read_bytes()
        self.binary.write_bytes(b"failed replacement")
        with self.assertRaisesRegex(ValueError, "Mach-O"):
            self.pack()
        self.assertEqual((self.destination / NATIVE_APP / "Contents/MacOS" / NATIVE_BINARY).read_bytes(), old_app_bytes)
        self.assertEqual((self.destination / NATIVE_MANIFEST).read_bytes(), old_manifest)

    def test_replacement_rollback_keeps_last_good_bundle_on_install_failure(self):
        original = self.pack()
        old_manifest = Path(original["manifest"]).read_bytes()
        self.binary.write_bytes(self.binary.read_bytes() + b"changed")
        real_replace = os.replace
        failed = False

        def replace(source, destination):
            nonlocal failed
            if Path(source).name == NATIVE_MANIFEST and Path(destination).parent == self.destination and not failed:
                failed = True
                raise OSError("fixture failed atomic replacement")
            return real_replace(source, destination)

        with mock.patch("fleetworks_candidate.os.replace", side_effect=replace):
            with self.assertRaisesRegex(OSError, "failed atomic replacement"):
                self.pack()
        self.assertEqual((self.destination / NATIVE_MANIFEST).read_bytes(), old_manifest)
        self.assertFalse((self.destination / NATIVE_APP / "Contents/MacOS" / NATIVE_BINARY).read_bytes().endswith(b"changed"))

    def test_archive_identities_are_immutable_and_unrelated_apps_are_not_overwritten(self):
        first = self.pack(archive=True)
        before = Path(first["archive"]).read_bytes()
        with self.assertRaisesRegex(ValueError, "immutable"):
            self.pack(archive=True)
        self.assertEqual(Path(first["archive"]).read_bytes(), before)
        (self.destination / NATIVE_MANIFEST).unlink()
        with self.assertRaisesRegex(ValueError, "owned app/manifest pair"):
            self.pack()
        self.assertTrue((self.destination / NATIVE_APP).is_dir())

    def test_rejects_unbundled_libraries_without_a_build_or_launch(self):
        def host_dependency(command, **_kwargs):
            return subprocess.CompletedProcess(command, 0, f"{command[2]}:\n\t/opt/homebrew/lib/fixture.dylib (compatibility version 1.0.0)\n", "")

        with self.assertRaisesRegex(ValueError, "unbundled/non-system"):
            self.pack(runner=host_dependency)
        self.assertFalse(self.destination.exists())

    def test_rejects_minimum_os_below_resource_floor_and_unsafe_outputs(self):
        with self.assertRaisesRegex(ValueError, "cannot be lower"):
            self.pack(minimum_os="12.0")
        for path in ("/Applications/review", str(Path.home() / ".fleetworks/review"), "/System/review"):
            with self.subTest(path=path), self.assertRaisesRegex(ValueError, "review directory"):
                native_output(path, "x86_64-apple-darwin", "debug")

    def test_cargo_artifact_selection_honors_absolute_custom_target_paths(self):
        for package_id in ("path+file:///repo/apps/fleetworks-desktop#0.2.1",
                           "path+file:///repo/apps/desktop#fleetworks-desktop@0.2.1",
                           "fleetworks-desktop 0.2.1 (path+file:///repo/apps/desktop)"):
            output = "\n".join(json.dumps(item) for item in [
                {"reason": "compiler-artifact", "target": {"name": NATIVE_BINARY, "kind": ["bin"]},
                 "package_id": package_id, "executable": str(self.binary)},
                {"reason": "build-finished", "success": True},
            ])
            self.assertEqual(cargo_executable(output), self.binary)
        with self.assertRaisesRegex(ValueError, "exactly one"):
            cargo_executable('{"reason":"build-finished","success":false}')
        with self.assertRaisesRegex(ValueError, "valid JSON"):
            cargo_executable("not a Cargo JSON message")

    def test_agent_build_uses_isolated_wrapper_and_numeric_apple_versions(self):
        command = cargo_native_command("x86_64-apple-darwin", "release", agent=True, root=self.root)
        self.assertEqual(command[1], str(self.root / "scripts/agent_cargo.py"))
        self.assertIn("--locked", command)
        self.assertIn("--release", command)
        self.assertNotIn("--workspace", command)
        host_debug = cargo_native_command("x86_64-apple-darwin", "debug", agent=True, root=self.root, implicit_host=True)
        self.assertIn("--locked", host_debug)
        self.assertNotIn("--target", host_debug)
        self.assertNotIn("--release", host_debug)
        explicit_debug = cargo_native_command("x86_64-apple-darwin", "debug", agent=True, root=self.root)
        self.assertEqual(explicit_debug[explicit_debug.index("--target") + 1], "x86_64-apple-darwin")
        self.assertEqual(apple_versions("0.2.1-beta.1+review"), ("0.2.1", "1.2.1"))
        with self.assertRaisesRegex(ValueError, "numeric bundle version"):
            apple_versions("0.2.1", "0.2.1-beta")

    def test_explicit_channel_version_is_bound_to_bundle_archive_and_verifier(self):
        version = "0.3.0+dev.g" + "1" * 40
        result = self.pack(version=version, archive=True)
        manifest = json.loads(Path(result["manifest"]).read_text())
        self.assertEqual(manifest["version"], version)
        self.assertIn("Fleetworks-" + version + "-", Path(result["archive"]).name)
        with (Path(result["app"]) / "Contents/Info.plist").open("rb") as source:
            self.assertEqual(plistlib.load(source)["CFBundleShortVersionString"], "0.3.0")
        archive = Path(result["archive"])
        destination = self.root / "channel download"
        command = ["fleetworks_candidate.py", "verify-native", "--archive", str(archive),
                   "--sha256", result["sha256"], "--revision", "1" * 40,
                   "--target", "x86_64-apple-darwin", "--rune-revision", "2" * 40,
                   "--version", version, "--directory", str(destination)]
        output = io.StringIO()
        with mock.patch.object(sys, "argv", command), mock.patch("sys.stdout", output), \
             mock.patch("fleetworks_candidate._run", side_effect=lambda args, **_: self.command_runner(args).stdout):
            self.assertEqual(main(), 0)
        self.assertEqual(json.loads(output.getvalue())["version"], version)
        self.assertTrue((destination / NATIVE_APP).is_dir())

    def test_explicit_version_is_strict_safe_and_preserves_source_baseline(self):
        baseline = self.root / "version.txt"
        baseline.write_text("0.2.1\n")
        self.assertEqual(artifact_version(root=self.root), "0.2.1")
        for version in ("0.3.0-nightly.2.g" + "1" * 40, "0.3.0+main.g" + "1" * 40):
            with self.subTest(version=version):
                self.assertEqual(artifact_version(version, root=self.root), version)
        for version in ("../0.3.0", "0.3.0\npublish=true", "01.2.3", "0.3.0-01", "0.3.0-..", "0.3.0+", "0.3.0+" + "x" * 161):
            with self.subTest(version=version), self.assertRaises(ValueError):
                artifact_version(version, root=self.root)
        self.assertEqual(baseline.read_text(), "0.2.1\n")

    def verify(self, result, **overrides):
        arguments = dict(expected_digest=result["sha256"], version="0.2.1",
                         target="x86_64-apple-darwin", revision="1" * 40,
                         rune_revision="2" * 40, runner=self.command_runner)
        arguments.update(overrides)
        return extract_native(result["archive"], self.root / "download check", **arguments)

    def test_downloaded_zip_checks_exact_identity_hashes_architecture_and_permissions(self):
        result = self.pack(archive=True)
        app, manifest = self.verify(result)
        self.assertEqual((app / "Contents/MacOS" / NATIVE_BINARY).read_bytes(), self.binary.read_bytes())
        self.assertEqual(manifest["revision"], "1" * 40)
        inventory = result["package_inventory"]
        self.assertEqual(inventory["model_assets"], {})
        self.assertIsNone(inventory["inbox_qa_pack"])
        self.assertEqual(manifest["verification"]["gui_launch"], "not_run")
        self.assertEqual([cmd[:2] for cmd in self.commands], [["otool", "-L"], ["strip", "-S"], ["otool", "-L"]])

    def test_compiled_model_inventory_matches_the_companion_inputs(self):
        pack, digests, _ = fixture_inbox_pack(self, "x86_64-apple-darwin")
        result = self.pack(companion_binary=self.binary, compiled_models=True,
                           inbox_pack_archive=pack, inbox_pack_digests=digests)
        models = result["package_inventory"]["model_assets"]
        self.assertEqual(set(models), {"dense", "vigil"})
        for name, source in COMPILED_MODELS.items():
            staged = Path(result["app"]) / models[name]["relative_path"]
            self.assertEqual(staged.read_bytes(), source.read_bytes())
            self.assertEqual(models[name]["sha256"], sha256(source))

    def test_conflicting_compiled_model_fails_closed(self):
        source = self.resources / MODEL_RESOURCES["dense"]
        source.parent.mkdir(parents=True)
        source.write_bytes(b"wrong weights")
        pack, digests, _ = fixture_inbox_pack(self, "x86_64-apple-darwin")
        with self.assertRaisesRegex(ValueError, "Conflicting compiled model"):
            self.pack(companion_binary=self.binary, compiled_models=True,
                      inbox_pack_archive=pack, inbox_pack_digests=digests)

    def test_release_validator_accepts_extracted_candidate_with_staged_models(self):
        from fleetworks_verify import REQUIRED_MODEL_ASSETS, _validate_single_package

        for name in ("dense/analysis-deep-sets.json", "vigil/v1.json", "bbk/fleetworks-moe.pt"):
            source = self.resources / "models" / name
            source.parent.mkdir(parents=True)
            source.write_bytes(name.encode())
        pack, digests, _ = fixture_inbox_pack(self, "x86_64-apple-darwin")
        result = self.pack(archive=True, dirty=False, companion_binary=self.binary,
                           inbox_pack_archive=pack, inbox_pack_digests=digests)
        app, manifest = self.verify(result)
        inventory = result["package_inventory"]
        self.assertEqual(inventory["manifest_sha256"], sha256(app / "Contents/Resources/fleetworks-manifest.json"))
        self.assertEqual(inventory["manifest_sha256"], sha256(Path(result["manifest"])))
        self.assertEqual(inventory["model_assets"], {
            model: {"relative_path": f"Contents/Resources/{name}", "sha256": sha256(self.resources / name)}
            for model, name in MODEL_RESOURCES.items()
        })
        self.assertEqual(inventory["inbox_qa_pack"], manifest["inbox_qa_pack"])
        report = _validate_single_package(
            "macos-x86_64", manifest, result["manifest"], app, REQUIRED_MODEL_ASSETS
        )
        self.assertEqual(report["errors"], [])
        self.assertEqual(set(report["models"]), {"dense", "vigil", "bbk", "assistant"})

    def test_downloaded_zip_verifies_bundled_inbox_pack_and_exact_worker_mode(self):
        target = "x86_64-apple-darwin"
        pack, digests, receipt = fixture_inbox_pack(self, target, run_attempt=3)
        result = self.pack(archive=True, companion_binary=self.binary,
                           inbox_pack_archive=pack, inbox_pack_digests=digests)
        relative = "Contents/Resources/inbox-qa-pack"
        app, manifest = self.verify(result)
        self.assertEqual(manifest["inbox_qa_pack"], {
            "relative_path": relative, "model_target": "gpt2-small",
            "manifest_sha256": receipt["manifest_sha256"], "archive_sha256": receipt["archive_sha256"],
            "run_attempt": 3,
        })
        worker = f"{relative}/{qa_pack.WORKER}"
        self.assertEqual((app / worker).stat().st_mode & 0o777, 0o755)
        self.assertEqual(manifest["files"][worker], sha256(self.binary))
        self.assertEqual(manifest["files"][f"{relative}/{qa_pack.MANIFEST}"], receipt["manifest_sha256"])

        archive = Path(result["archive"])
        with zipfile.ZipFile(archive) as original:
            entries = [(entry, original.read(entry)) for entry in original.infolist()]
        with zipfile.ZipFile(archive, "w") as changed:
            for entry, payload in entries:
                if entry.filename == NATIVE_APP + "/" + worker:
                    entry.external_attr = 0o100644 << 16
                changed.writestr(entry, payload)
        result["sha256"] = sha256(archive)
        archive.with_name(archive.name + ".sha256").write_text(checksum_line(archive, result["sha256"]))
        with self.assertRaisesRegex(ValueError, "entry type, permissions or encryption"):
            extract_native(archive, self.root / "invalid pack download", expected_digest=result["sha256"],
                           version="0.2.1", target=target, revision="1" * 40, rune_revision="2" * 40,
                           runner=self.command_runner)

    def test_macos_assistant_pack_carries_the_original_native_pins(self):
        for target, cpu in (("x86_64-apple-darwin", 0x01000007), ("aarch64-apple-darwin", 0x0100000C)):
            with self.subTest(target=target):
                self.binary.write_bytes(struct.pack("<8I", 0xFEEDFACF, cpu, 3, 2, 0, 0, 0, 0) + b"native fixture")
                pack, digests, _ = fixture_inbox_pack(self, target)
                result = self.pack(target=target, companion_binary=self.binary,
                                   inbox_pack_archive=pack, inbox_pack_digests=digests)
                bundle = Path(result["app"])
                output = self.root / target
                path = "Contents/Resources/fleetworks-manifest.json"
                receipt = fleetworks_packs.split(bundle, target, "1" * 40,
                                                 sha256(bundle / path), output, archives=True)
                with zipfile.ZipFile(output / receipt["archives"]["assistant"]["file"]) as archive:
                    self.assertEqual(archive.read(path), (bundle / path).read_bytes())
                    manifest = json.loads(archive.read(path))
                    prefix = "Contents/Resources/inbox-qa-pack/"
                    self.assertEqual(manifest["inbox_qa_pack"]["manifest_sha256"],
                                     hashlib.sha256(archive.read(prefix + "manifest.json")).hexdigest())
                    self.assertIn(prefix + qa_pack.WORKER, archive.namelist())
                with zipfile.ZipFile(output / receipt["archives"]["embedded"]["file"]) as archive:
                    self.assertNotIn(path, archive.namelist())
                    self.assertIn("Contents/MacOS/argos-api-host", archive.namelist())

    def test_desktop_refresh_retains_the_hosted_companion_and_assistant(self):
        target = "x86_64-apple-darwin"
        pack, digests, _ = fixture_inbox_pack(self, target)
        hosted = self.pack(dirty=False, companion_binary=self.binary,
                           inbox_pack_archive=pack, inbox_pack_digests=digests)
        self.destination = self.root / "local refresh"
        self.commands.clear()
        refreshed = self.pack(revision="3" * 40, retained_embedded=(Path(hosted["app"]), hosted["identity"]))

        old, new = hosted["identity"], refreshed["identity"]
        self.assertEqual(new["revision"], "3" * 40)
        self.assertEqual(new["companion"], old["companion"])
        self.assertEqual(new["inbox_qa_pack"], old["inbox_qa_pack"])
        self.assertEqual(new["dependency_provenance"]["embedded_bundle"]["revision"], old["revision"])
        relative = old["inbox_qa_pack"]["relative_path"]
        worker = f"{relative}/{qa_pack.WORKER}"
        self.assertEqual(new["files"][worker], old["files"][worker])
        self.assertEqual(sum(cmd[:2] == ["strip", "-S"] for cmd in self.commands), 1)
        self.assertFalse((self.root / "invalid pack download").exists())

    def test_bundled_inbox_pack_requires_paired_exact_receipt_and_companion(self):
        with self.assertRaisesRegex(ValueError, "Embedded packages require"):
            self.pack(companion_binary=self.binary)
        pack, digests, receipt = fixture_inbox_pack(self, "x86_64-apple-darwin")
        with self.assertRaisesRegex(ValueError, "both --inbox-pack-archive and --inbox-pack-digests"):
            self.pack(companion_binary=self.binary, inbox_pack_archive=pack)
        with self.assertRaisesRegex(ValueError, "requires the Embedded companion"):
            self.pack(inbox_pack_archive=pack, inbox_pack_digests=digests)
        for changed, error in (
            ({"source_sha": "0" * 40}, "exact native revision"),
            ({"target": "aarch64-apple-darwin"}, "exact native revision"),
            ({"archive_bytes": receipt["archive_bytes"] + 1}, "archive size"),
            ({"archive_sha256": "0" * 64}, "pack archive SHA-256 mismatch"),
            ({"manifest_sha256": "0" * 64}, "pack manifest SHA-256 mismatch"),
        ):
            with self.subTest(changed=changed), self.assertRaisesRegex(ValueError, error):
                digests.write_text(json.dumps(receipt | changed), encoding="utf-8")
                self.pack(archive=True, companion_binary=self.binary,
                          inbox_pack_archive=pack, inbox_pack_digests=digests)
        self.assertFalse((self.destination / NATIVE_APP).exists())

    def test_downloaded_zip_rejects_wrong_digest_pin_and_dirty_release_before_extraction(self):
        result = self.pack(archive=True)
        for overrides, message in [
            ({"expected_digest": "0" * 64}, "packaging job's SHA-256"),
            ({"rune_revision": "3" * 40}, "manifest does not match"),
            ({"require_clean": True}, "clean source identity"),
        ]:
            with self.subTest(overrides=overrides), self.assertRaisesRegex(ValueError, message):
                self.verify(result, **overrides)
            self.assertFalse((self.root / "download check").exists())

    def test_downloaded_zip_rejects_unsafe_paths_even_with_matching_outer_digest(self):
        result = self.pack(archive=True)
        archive = Path(result["archive"])
        with zipfile.ZipFile(archive, "w") as output:
            entry = zipfile.ZipInfo("../escape")
            entry.create_system = 3
            entry.external_attr = 0o100644 << 16
            output.writestr(entry, b"unsafe")
        result["sha256"] = sha256(archive)
        archive.with_suffix(".zip.sha256").write_text(checksum_line(archive, result["sha256"]))
        with self.assertRaisesRegex(ValueError, "unsafe or unexpected path"):
            self.verify(result)
        self.assertFalse((self.root / "escape").exists())
        self.assertFalse((self.root / "download check").exists())

    def test_downloaded_zip_reads_each_file_once_and_checks_staged_bytes(self):
        result = self.pack(archive=True)
        opened = []
        original = zipfile.ZipFile.open

        def observe(archive, name, *args, **kwargs):
            opened.append(name if isinstance(name, str) else name.filename)
            return original(archive, name, *args, **kwargs)

        with zipfile.ZipFile(result["archive"]) as archive:
            files = [item.filename for item in archive.infolist() if not item.is_dir()]
        with mock.patch.object(zipfile.ZipFile, "open", observe):
            self.verify(result)
        self.assertCountEqual(opened, files)

    def test_downloaded_zip_rejects_corrupted_staging_before_publish(self):
        result = self.pack(archive=True)

        def corrupt(source, output, *, length):
            output.write(source.read(length) + b"changed")

        with mock.patch("fleetworks_candidate.shutil.copyfileobj", side_effect=corrupt):
            with self.assertRaisesRegex(ValueError, "file digest mismatch"):
                self.verify(result)
        self.assertFalse((self.root / "download check").exists())
        self.assertFalse(list(self.root.glob(".fleetworks-extract-*")))

    def test_downloaded_zip_rejects_changed_binary_before_publish(self):
        result = self.pack(archive=True)
        archive = Path(result["archive"])
        with zipfile.ZipFile(archive) as original:
            entries = [(entry, original.read(entry)) for entry in original.infolist()]
        with zipfile.ZipFile(archive, "w") as changed:
            for entry, payload in entries:
                if entry.filename.endswith("/MacOS/" + NATIVE_BINARY):
                    payload += b"changed"
                changed.writestr(entry, payload)
        result["sha256"] = sha256(archive)
        archive.with_suffix(".zip.sha256").write_text(checksum_line(archive, result["sha256"]))
        with self.assertRaisesRegex(ValueError, "file digest mismatch"):
            self.verify(result)
        self.assertFalse((self.root / "download check").exists())

    def test_new_zip_requires_pinned_files_and_old_format_still_verifies(self):
        path_prefix = "Contents/Resources/datasets/"
        actor = path_prefix + self.dataset_pins["datasets"]["actor_catalog"]["filename"]
        manifest_path = NATIVE_APP + "/Contents/Resources/fleetworks-manifest.json"
        for legacy in (False, True):
            with self.subTest(legacy=legacy):
                result = self.pack(archive=True, attempt="3" if legacy else "2")
                archive = Path(result["archive"])
                with zipfile.ZipFile(archive) as original:
                    entries = [(entry, original.read(entry)) for entry in original.infolist()]
                with zipfile.ZipFile(archive, "w") as changed:
                    for entry, payload in entries:
                        relative = entry.filename.partition("/")[2]
                        if relative == actor or legacy and relative.startswith(path_prefix):
                            continue
                        if entry.filename == manifest_path:
                            manifest = json.loads(payload)
                            del manifest["files"][actor]
                            if legacy:
                                manifest["format"] = LEGACY_NATIVE_FORMAT
                                del manifest["default_datasets"]
                                manifest["files"] = {name: digest for name, digest in manifest["files"].items()
                                                     if not name.startswith(path_prefix)}
                            payload = json.dumps(manifest).encode("utf-8")
                        changed.writestr(entry, payload)
                result["sha256"] = sha256(archive)
                archive.with_suffix(".zip.sha256").write_text(checksum_line(archive, result["sha256"]))
                if legacy:
                    app, manifest = self.verify(result)
                    self.assertEqual(manifest["format"], LEGACY_NATIVE_FORMAT)
                    self.assertFalse((app / path_prefix).exists())
                else:
                    with self.assertRaisesRegex(ValueError, "missing a matching default dataset"):
                        self.verify(result)
                    self.assertFalse((self.root / "download check").exists())


class NativePackageSetTests(unittest.TestCase):
    revision = "1" * 40
    rune_revision = "2" * 40
    version = "0.2.1-nightly.1.g1111111"
    targets = ("x86_64-unknown-linux-gnu", "x86_64-apple-darwin", "aarch64-apple-darwin")

    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name).resolve()
        fixture_datasets(self)
        self.resources = self.root / "resources"
        self.resources.mkdir()
        (self.resources / "fleetworks.svg").write_text('<svg xmlns="http://www.w3.org/2000/svg"/>')
        (self.resources / "Info.plist").write_bytes(plistlib.dumps({
            "CFBundleIdentifier": "dev.fleetworks.desktop", "LSMinimumSystemVersion": "13.0",
        }))
        for name in MODEL_RESOURCES.values():
            path = self.resources / name
            path.parent.mkdir(parents=True)
            path.write_bytes(name.encode())

    def build_fixture(self, target, *, revision=None, include_assistant=True, worker_filetype=2):
        revision = revision or self.revision
        work = self.root / target
        work.mkdir()
        binary = work / NATIVE_BINARY
        if target == self.targets[0]:
            binary.write_bytes(b"\x7fELF\x02\x01" + b"\x00" * 10 + struct.pack("<HH", 3, 62))
        else:
            cpu = 0x01000007 if target == self.targets[1] else 0x0100000C
            binary.write_bytes(struct.pack("<8I", 0xFEEDFACF, cpu, 0, 2, 0, 0, 0, 0))
        binary.chmod(0o755)
        worker = binary
        if worker_filetype != 2:
            worker = work / "worker"
            worker.write_bytes(struct.pack("<8I", 0xFEEDFACF, cpu, 0, worker_filetype, 0, 0, 0, 0))
            worker.chmod(0o755)

        def runner(command, **_kwargs):
            listings = {"readelf": "(NEEDED) Shared library: [libc.so.6]",
                        "otool": f"{binary}:\n\t/usr/lib/libSystem.B.dylib", "strip": ""}
            return subprocess.CompletedProcess(command, 0, listings[command[0]], "")

        embedded = {}
        if include_assistant:
            archive, digests, _ = fixture_inbox_pack(self, target, worker=worker, revision=revision)
            embedded = dict(companion_binary=binary, inbox_pack_archive=archive, inbox_pack_digests=digests)
        return package_native(
            work / "dist", binary, self.resources, version=self.version, target=target, revision=revision,
            profile="release", rune_revision=self.rune_revision, toolchain="1.95.0", dirty=False,
            run_id="123", attempt="2", workflow="fixture", archive=True, runner=runner, **embedded,
        )

    def verify_set(self, fixtures):
        return verify_native_set(
            [(target, bundle["archive"], bundle["sha256"]) for target, bundle in fixtures],
            version=self.version, revision=self.revision, rune_revision=self.rune_revision, profile="release",
        )

    def test_cli_verifies_all_three_immutable_candidate_archives(self):
        fixtures = [(target, self.build_fixture(target)) for target in self.targets]
        mac = fixtures[-1][1]
        Path(mac["manifest"]).rename(Path(mac["archive"]).with_suffix(".manifest.json"))
        argv = ["fleetworks_candidate.py", "verify-native-set", "--version", self.version,
                "--revision", self.revision, "--rune-revision", self.rune_revision]
        for target, bundle in fixtures:
            argv.extend(("--package", target, bundle["archive"], bundle["sha256"]))
        with mock.patch.object(sys, "argv", argv), mock.patch("sys.stdout", new_callable=io.StringIO) as output, \
                mock.patch("fleetworks_candidate.subprocess.run", side_effect=AssertionError("external command")):
            self.assertEqual(main(), 0)
        report = json.loads(output.getvalue())
        self.assertEqual(report["revision"], self.revision)
        self.assertEqual(report["installed_verification"], "not_run")
        self.assertEqual(report["dependency_inspection"], "not_run")
        self.assertEqual(set(report["packages"]), set(self.targets))
        for target, bundle in fixtures:
            package = report["packages"][target]
            self.assertEqual(package["sha256"], bundle["sha256"])
            self.assertEqual(set(package["model_assets"]), set(MODEL_RESOURCES))
            self.assertEqual(package["assistant_worker_mode"], "0755")
            self.assertEqual(package["assistant_manifest_sha256"], bundle["identity"]["inbox_qa_pack"]["manifest_sha256"])

    def test_rejects_missing_duplicate_and_other_revision_packages(self):
        fixtures = [(target, self.build_fixture(target, revision="3" * 40 if index == 2 else None))
                    for index, target in enumerate(self.targets)]
        for invalid in (fixtures[:2], fixtures[:2] + fixtures[:1]):
            with self.subTest(targets=[target for target, _ in invalid]), \
                    self.assertRaisesRegex(ValueError, "Provide exactly one"):
                self.verify_set(invalid)
        with self.assertRaisesRegex(ValueError, "aarch64-apple-darwin: Native manifest does not match"):
            self.verify_set(fixtures)

    def test_rejects_altered_retained_manifest_and_wrong_job_digest(self):
        fixtures = [(target, self.build_fixture(target)) for target in self.targets]
        target, bundle = fixtures[0]
        first = [(target, dict(bundle, sha256="0" * 64)), *fixtures[1:]]
        with self.assertRaisesRegex(ValueError, "packaging job's SHA-256"):
            self.verify_set(first)
        retained = Path(bundle["manifest"])
        retained.write_bytes(retained.read_bytes() + b"\n")
        with self.assertRaisesRegex(ValueError, "Retained manifest does not match"):
            self.verify_set(fixtures)

    def test_extraction_failure_keeps_review_directory_unchanged_and_allows_retry(self):
        def disk_full(source, output, *, length):
            output.write(source.read(1))
            raise OSError(errno.ENOSPC, "No space left on device")

        for target in self.targets:
            with self.subTest(target=target):
                bundle = self.build_fixture(target)
                review = self.root / target / "review"
                options = dict(expected_digest=bundle["sha256"], version=self.version, target=target,
                               revision=self.revision, rune_revision=self.rune_revision, profile="release",
                               require_clean=True, verify_libraries=False)
                with mock.patch("fleetworks_candidate.shutil.copyfileobj", side_effect=disk_full):
                    with self.assertRaises(OSError) as failure:
                        extract_native(bundle["archive"], review, **options)
                    self.assertEqual(failure.exception.errno, errno.ENOSPC)
                self.assertFalse(review.exists())
                self.assertFalse(list(review.parent.glob(".fleetworks-extract-*")))

                review.mkdir()
                review.chmod(0o750)
                with mock.patch("fleetworks_candidate._validate_extracted_inbox_pack",
                                side_effect=ValueError("Late Assistant worker validation failure")):
                    with self.assertRaisesRegex(ValueError, "Late Assistant worker"):
                        extract_native(bundle["archive"], review, **options)
                self.assertEqual(list(review.iterdir()), [])
                self.assertFalse(list(review.parent.glob(".fleetworks-extract-*")))

                app, manifest = extract_native(bundle["archive"], review, **options)
                self.assertEqual(app.parent, review)
                self.assertTrue(app.is_dir())
                self.assertEqual(manifest, bundle["identity"])
                self.assertEqual(review.stat().st_mode & 0o777, 0o750)

    def test_rejects_missing_required_model(self):
        fixtures = [(target, self.build_fixture(target)) for target in self.targets[:2]]
        (self.resources / MODEL_RESOURCES["bbk"]).unlink()
        fixtures.append((self.targets[2], self.build_fixture(self.targets[2])))
        with self.assertRaisesRegex(ValueError, "lacks a verified bbk model"):
            self.verify_set(fixtures)

    def test_rejects_client_only_archives_or_worker_libraries(self):
        mac = self.targets[1]
        fixtures = [(self.targets[0], self.build_fixture(self.targets[0])),
                    (mac, self.build_fixture(mac, worker_filetype=6))]
        last = self.targets[2]
        fixtures.append((last, self.build_fixture(last, include_assistant=False)))
        with self.assertRaisesRegex(ValueError, "Mach-O input is not an executable"):
            self.verify_set(fixtures)
        with self.assertRaisesRegex(ValueError, "must contain Embedded and its pinned Assistant pack"):
            self.verify_set([fixtures[0], fixtures[2], fixtures[1]])


class NativeBuildProgressTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.binary = self.root / NATIVE_BINARY
        self.messages = "\n".join(json.dumps(message) for message in [
            {"reason": "compiler-artifact", "target": {"name": NATIVE_BINARY, "kind": ["bin"]},
             "package_id": "path+file:///fixture/apps/fleetworks-desktop#0.2.1", "executable": str(self.binary)},
            {"reason": "build-finished", "success": True},
        ])

    def test_cargo_progress_is_flushed_before_fake_compiler_exits_and_json_stays_exact(self):
        released = self.root / "release-fake-compiler"
        visible = threading.Event()
        output = io.StringIO()

        class ProgressStream:
            def write(self, value):
                output.write(value)

            def flush(self):
                if "Compiling fake native unit" in output.getvalue():
                    visible.set()

        # Deliberately omit a newline: progress must not wait for a line or EOF.
        script = """import pathlib, sys, time
sys.stderr.write('Compiling fake native unit'); sys.stderr.flush()
release = pathlib.Path(sys.argv[1])
deadline = time.monotonic() + 5
while not release.exists():
    if time.monotonic() > deadline: sys.exit(9)
    time.sleep(0.01)
sys.stdout.write(sys.argv[2]); sys.stdout.flush()
"""
        results = []
        errors = []

        def build():
            try:
                results.append(_run_cargo([sys.executable, "-u", "-c", script, str(released), self.messages], root=self.root, timeout=8))
            except BaseException as error:
                errors.append(error)

        with mock.patch("sys.stderr", ProgressStream()):
            worker = threading.Thread(target=build)
            worker.start()
            try:
                self.assertTrue(visible.wait(4), "compiler progress must be flushed before it is released to exit")
                self.assertTrue(worker.is_alive(), "visibility must precede child completion")
                self.assertEqual(results, [])
            finally:
                released.touch()
                worker.join(8)
        self.assertFalse(worker.is_alive())
        self.assertEqual(errors, [])
        self.assertEqual(results, [self.messages])
        self.assertEqual(cargo_executable(results[0]), self.binary)

    def test_failed_fake_compiler_preserves_live_diagnostics_and_bounded_error(self):
        diagnostic = "x" * 6000 + "fixture compiler error"
        script = "import sys; sys.stderr.write(sys.argv[1]); sys.stderr.flush(); sys.exit(7)"
        stream = io.StringIO()
        with mock.patch("sys.stderr", stream), self.assertRaises(ValueError) as failed:
            _run_cargo([sys.executable, "-u", "-c", script, diagnostic], root=self.root, timeout=5)
        self.assertEqual(stream.getvalue(), diagnostic)
        self.assertTrue(str(failed.exception).endswith("fixture compiler error"))
        self.assertLessEqual(len(str(failed.exception)), len(sys.executable) + len(" failed: ") + 4000)

    def test_fake_compiler_timeout_still_terminates_and_reports_timeout(self):
        script = "import sys, time; sys.stderr.write('building'); sys.stderr.flush(); time.sleep(10)"
        with mock.patch("sys.stderr", io.StringIO()), self.assertRaises(subprocess.TimeoutExpired):
            _run_cargo([sys.executable, "-u", "-c", script], root=self.root, timeout=0.1)

    def test_macos_ci_cargo_timeout_reaches_the_desktop_and_companion_builds(self):
        (self.root / "version.txt").write_text("0.2.1\n")
        (self.root / "Cargo.lock").write_text("synthetic lockfile\n")
        companion = self.messages.replace(NATIVE_BINARY, COMPANION_BINARY)
        result = {"app": str(self.root / NATIVE_APP)}
        for arch, target, selection, profile in (
            ("arm64", "aarch64-apple-darwin", "host", "debug"),
            ("x86_64", "x86_64-apple-darwin", "x86_64-apple-darwin", "release"),
        ):
            with self.subTest(target=target, profile=profile):
                info = PlatformInfo("Darwin", arch, arch, False, target, "1.95.0", target, "")
                cargo = mock.Mock(side_effect=[self.messages, companion])
                argv = [
                    "fleetworks_candidate.py", "build-native", "--target", selection, "--profile", profile,
                    "--cargo-timeout-seconds", "10800",
                    "--inbox-pack-archive", str(self.root / "pack.tar.gz"),
                    "--inbox-pack-digests", str(self.root / "digests.json"),
                ]
                with mock.patch("sys.argv", argv), mock.patch.dict(os.environ, {"GITHUB_ACTIONS": "true"}), \
                     mock.patch("sys.stderr", io.StringIO()), mock.patch("sys.stdout", io.StringIO()), \
                     mock.patch.multiple(
                         "fleetworks_candidate", ROOT=self.root, detect=lambda: info,
                         validate_toolchain=lambda *_: "1.95.0", native_output=lambda *_: self.root,
                         repository_identity=lambda **_: ("1" * 40, False),
                         locked_rune_revision=lambda: "2" * 40, _run=lambda *_: "",
                         _inbox_pack_receipt=lambda *_: None, _run_cargo=cargo,
                         package_native=lambda *_args, **_kwargs: result,
                     ):
                    self.assertEqual(main(), 0)
                self.assertEqual([call.kwargs["timeout"] for call in cargo.call_args_list], [10800, 10800])
                self.assertIn(NATIVE_BINARY, cargo.call_args_list[0].args[0])
                self.assertIn(COMPANION_BINARY, cargo.call_args_list[1].args[0])

    def test_cargo_timeout_override_is_bounded_and_macos_ci_only(self):
        for target, actions, value, message in (
            ("x86_64-apple-darwin", "true", "0", "must be between 1 and 10800"),
            ("x86_64-apple-darwin", "true", "10801", "must be between 1 and 10800"),
            ("x86_64-apple-darwin", "false", "10800", "requires a macOS GitHub Actions build"),
            ("x86_64-unknown-linux-gnu", "true", "10800", "requires a macOS GitHub Actions build"),
        ):
            with self.subTest(target=target, actions=actions, value=value):
                argv = ["fleetworks_candidate.py", "build-native", "--cargo-timeout-seconds", value]
                stderr = io.StringIO()
                with mock.patch("sys.argv", argv), mock.patch.dict(os.environ, {"GITHUB_ACTIONS": actions}), \
                     mock.patch("sys.stderr", stderr), mock.patch.multiple(
                         "fleetworks_candidate", detect=lambda: None, resolve_native_target=lambda *_: target,
                         validate_toolchain=mock.Mock(side_effect=AssertionError("invalid option reached build setup")),
                     ):
                    self.assertEqual(main(), 1)
                self.assertIn(message, stderr.getvalue())

    def test_build_stages_are_visible_before_operations_and_stdout_keeps_artifact_interface(self):
        (self.root / "version.txt").write_text("0.2.1\n")
        (self.root / "Cargo.lock").write_text("synthetic lockfile\n")
        args = SimpleNamespace(command="build-native", target="host", profile="debug", open=True,
                               agent=False, output=None, dry_run=False, revision=None, require_clean=False,
                               resources=self.root / "resources", minimum_macos=None, bundle_version=None,
                               run_id=None, run_attempt="1", workflow="fixture", archive=False)
        target = "x86_64-apple-darwin"
        info = SimpleNamespace(system="Darwin", native_target=target)
        stderr, stdout = io.StringIO(), io.StringIO()
        result = {"app": str(self.root / NATIVE_APP), "manifest": str(self.root / NATIVE_MANIFEST), "identity": {}}
        commands = []

        def detect():
            self.assertIn("Inspecting host", stderr.getvalue())
            return info

        def run(command, **_kwargs):
            self.assertIn("Checking Xcode", stderr.getvalue())
            commands.append(command)
            return "/fixture-sdk"

        def cargo(command, **kwargs):
            self.assertIn("Building fleetworks-desktop", stderr.getvalue())
            self.assertIn("--message-format=json-render-diagnostics", stderr.getvalue())
            self.assertNotIn("--target", command, "implicit host keeps its existing cache graph")
            self.assertNotIn("ARGOS_EMBED", kwargs["environment"])
            self.assertEqual(kwargs["timeout"], 3600)
            return self.messages

        def package(*_args, **_kwargs):
            self.assertIn("Packaging and validating", stderr.getvalue())
            return result

        def launch(*_args):
            self.assertTrue(stdout.getvalue().startswith(result["app"] + "\n"))
            return "fixture launch requested"

        with mock.patch("sys.stderr", stderr), mock.patch("sys.stdout", stdout), \
             mock.patch.multiple("fleetworks_candidate", ROOT=self.root, detect=detect,
                                 resolve_native_target=lambda *_: target, validate_toolchain=lambda *_: "1.95.0",
                                 native_output=lambda *_: self.root, repository_identity=lambda **_: ("1" * 40, False),
                                 locked_rune_revision=lambda: "2" * 40, _run=run, _run_cargo=cargo,
                                 package_native=package, open_native=launch):
            self.assertEqual(native_main(args), 0)
        self.assertEqual(commands, [["xcode-select", "-p"], ["xcrun", "--sdk", "macosx", "--show-sdk-path"]])
        artifact_output = stdout.getvalue().removeprefix(result["app"] + "\n").removesuffix("fixture launch requested\n")
        self.assertEqual(json.loads(artifact_output), {key: value for key, value in result.items() if key != "identity"})

    def test_launch_stages_precede_fake_open_and_running_app_is_preserved(self):
        target = "x86_64-apple-darwin"
        info = SimpleNamespace(system="Darwin", native_target=target)
        stream = io.StringIO()
        commands = []

        def runner(command, **_kwargs):
            commands.append(command)
            if command[0] == "ps":
                self.assertIn("Checking whether Fleetworks", stream.getvalue())
            else:
                self.assertEqual(command[0], "open")
                self.assertIn("through Launch Services", stream.getvalue())
            return subprocess.CompletedProcess(command, 0, "", "")

        with mock.patch("sys.stderr", stream), mock.patch.dict(os.environ, {}, clear=True):
            self.assertIn("Requested Launch Services", open_native(self.root / NATIVE_APP, info, target, runner=runner))
        self.assertEqual(commands, [["ps", "-axo", "comm="], ["open", str(self.root / NATIVE_APP)]])
        with mock.patch("sys.stderr", io.StringIO()):
            response = open_native(self.root / NATIVE_APP, info, target, runner=lambda command, **_: subprocess.CompletedProcess(command, 0, "/fixture/fleetworks-desktop\n", ""))
        self.assertIn("already running", response)

    def test_local_review_open_forwards_only_socket_path(self):
        target = "x86_64-apple-darwin"
        info = SimpleNamespace(system="Darwin", native_target=target)
        commands = []

        def runner(command, **_kwargs):
            commands.append(command)
            return subprocess.CompletedProcess(command, 0, "", "")

        with mock.patch("sys.stderr", io.StringIO()), mock.patch.dict(
            os.environ, {"FLEETWORKS_LOCAL_REVIEW_APPROVAL_SOCKET": "/tmp/fw-review.sock"}
        ):
            open_native(self.root / NATIVE_APP, info, target, runner=runner)
        self.assertEqual(commands, [
            ["ps", "-axo", "comm="],
            ["open", "--env", "FLEETWORKS_LOCAL_REVIEW_APPROVAL_SOCKET=/tmp/fw-review.sock", str(self.root / NATIVE_APP)],
        ])

    def test_local_review_open_rejects_relative_socket(self):
        target = "x86_64-apple-darwin"
        info = SimpleNamespace(system="Darwin", native_target=target)
        commands = []

        def runner(command, **_kwargs):
            commands.append(command)
            return subprocess.CompletedProcess(command, 0, "", "")

        with mock.patch("sys.stderr", io.StringIO()), mock.patch.dict(
            os.environ, {"FLEETWORKS_LOCAL_REVIEW_APPROVAL_SOCKET": "review.sock"}
        ), self.assertRaisesRegex(ValueError, "absolute macOS UNIX socket"):
            open_native(self.root / NATIVE_APP, info, target, runner=runner)
        self.assertEqual(commands, [["ps", "-axo", "comm="]])


class LinuxNativeCandidateTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name).resolve()
        self.datasets, self.dataset_pins = fixture_datasets(self)
        self.binary = self.root / "target output" / NATIVE_BINARY
        self.binary.parent.mkdir()
        elf_header = (
            b"\x7fELF"
            + bytes([2, 1, 1, 0, 0])
            + b"\x00" * 7
            + struct.pack("<HHI", 3, 62, 1)
            + b"\x00" * 40
        )
        self.binary.write_bytes(elf_header + b"linux native payload")
        self.binary.chmod(0o755)
        self.resources = self.root / "resources"
        self.resources.mkdir()
        (self.resources / "fleetworks.svg").write_text('<svg xmlns="http://www.w3.org/2000/svg"/>')
        self.destination = self.root / "linux bundle out"
        self.commands = []

    def runner(self, command, **_kwargs):
        self.commands.append(command)
        if command[:2] == ["strip", "--strip-debug"]:
            return subprocess.CompletedProcess(command, 0, "", "")
        self.assertEqual(command[:2], ["readelf", "-d"])
        return subprocess.CompletedProcess(
            command,
            0,
            " 0x0000000000000001 (NEEDED)             Shared library: [libc.so.6]\n"
            " 0x0000000000000001 (NEEDED)             Shared library: [libdbus-1.so.3]\n"
            " 0x0000000000000001 (NEEDED)             Shared library: [libvulkan.so.1]\n",
            "",
        )

    def pack(self, **overrides):
        kwargs = dict(
            target="x86_64-unknown-linux-gnu",
            profile="debug",
            revision="1" * 40,
            dirty=True,
            toolchain="1.95.0",
            rune_revision="2" * 40,
            resources=self.resources,
            runner=self.runner,
            version="0.2.1",
            archive=False,
        )
        kwargs.update(overrides)
        return package_native(self.destination, self.binary, **kwargs)

    def test_split_packs_account_for_every_byte_and_reject_damage(self):
        target = "x86_64-unknown-linux-gnu"
        pack, digests, _ = fixture_inbox_pack(self, target)
        result = self.pack(companion_binary=self.binary, compiled_models=True,
                           inbox_pack_archive=pack, inbox_pack_digests=digests)
        bundle, manifest = Path(result["app"]), Path(result["manifest"])
        output = self.root / "packs"
        receipt = fleetworks_packs.split(bundle, target, "1" * 40, sha256(manifest), output, archives=True)
        self.assertEqual(sum(receipt["bytes_by_owner"].values()),
                         sum(path.stat().st_size for path in bundle.rglob("*") if path.is_file()))
        names = {}
        for group in ("embedded", "assistant"):
            package = output / receipt["archives"][group]["file"]
            with zipfile.ZipFile(package) as archive:
                names[group] = set(archive.namelist())
                self.assertNotIn("bin/fleetworks-desktop", names[group])
                for name in names[group]:
                    self.assertEqual(archive.read(name), (bundle / name).read_bytes())
        self.assertTrue(names["assistant"].isdisjoint(names["embedded"]))
        self.assertIn("bin/argos-api-host", names["embedded"])
        self.assertIn("share/fleetworks/fleetworks-manifest.json", names["assistant"])
        self.assertEqual(receipt["files"]["share/fleetworks/fleetworks-manifest.json"]["sha256"],
                         sha256(manifest))
        self.assertTrue(any(name.endswith("bin/fleetworks-assistant-bert") for name in names["assistant"]))
        (bundle / "bin/argos-api-host").write_bytes(b"damaged")
        with self.assertRaisesRegex(ValueError, "digest differs"):
            fleetworks_packs.split(bundle, target, "1" * 40, sha256(manifest), self.root / "bad", archives=True)
        self.assertFalse((self.root / "bad").exists())

    def test_split_rejects_a_manifest_without_the_pinned_worker(self):
        target = "x86_64-unknown-linux-gnu"
        pack, digests, _ = fixture_inbox_pack(self, target)
        result = self.pack(companion_binary=self.binary, inbox_pack_archive=pack,
                           inbox_pack_digests=digests)
        bundle = Path(result["app"])
        manifest = bundle / "share/fleetworks/fleetworks-manifest.json"
        data = json.loads(manifest.read_bytes())
        worker = data["inbox_qa_pack"]["relative_path"] + "/" + qa_pack.WORKER
        del data["files"][worker]
        (bundle / worker).unlink()
        manifest.write_text(json.dumps(data))
        with self.assertRaisesRegex(ValueError, "declared Inbox pack inventory"):
            fleetworks_packs.split(bundle, target, "1" * 40, sha256(manifest),
                                   self.root / "empty", archives=True)
        self.assertFalse((self.root / "empty").exists())

    def test_compiled_model_inventory_matches_the_companion_inputs(self):
        pack, digests, _ = fixture_inbox_pack(self, "x86_64-unknown-linux-gnu")
        result = self.pack(companion_binary=self.binary, compiled_models=True,
                           inbox_pack_archive=pack, inbox_pack_digests=digests)
        models = result["package_inventory"]["model_assets"]
        self.assertEqual(set(models), {"dense", "vigil"})
        for name, source in COMPILED_MODELS.items():
            staged = Path(result["app"]) / models[name]["relative_path"]
            self.assertEqual(staged.read_bytes(), source.read_bytes())
            self.assertEqual(models[name]["sha256"], sha256(source))

    def test_tarball_bundles_the_inbox_worker_without_an_activation_pointer(self):
        target = "x86_64-unknown-linux-gnu"
        pack, digests, receipt = fixture_inbox_pack(self, target)
        result = self.pack(archive=True, companion_binary=self.binary,
                           inbox_pack_archive=pack, inbox_pack_digests=digests)
        app, manifest = extract_native(
            result["archive"], self.root / "extracted pack", expected_digest=result["sha256"],
            version="0.2.1", target=target, revision="1" * 40, rune_revision="2" * 40,
            runner=self.runner,
        )
        relative = "share/fleetworks/resources/inbox-qa-pack"
        self.assertEqual(manifest["inbox_qa_pack"], {
            "relative_path": relative, "model_target": "gpt2-small",
            "manifest_sha256": receipt["manifest_sha256"], "archive_sha256": receipt["archive_sha256"],
        })
        worker = app / relative / qa_pack.WORKER
        self.assertEqual(worker.stat().st_mode & 0o777, 0o755)
        self.assertEqual(worker.read_bytes(), self.binary.read_bytes())
        self.assertFalse(list(app.rglob("qa-pack.json")))

    def test_packages_relocatable_linux_tarball_without_xcode_and_verifies_roundtrip(self):
        (self.resources / "Fleetworks.icns").write_bytes(b"unneeded Mac app icon")
        result = self.pack(archive=True)
        archive = Path(result["archive"])
        self.assertTrue(archive.name.endswith("-x86_64-unknown-linux-gnu.tar.gz"))
        bundle = Path(result["app"])
        self.assertEqual(bundle.name, "Fleetworks-linux-x86_64")
        desktop = (bundle / "share/applications/fleetworks.desktop").read_text()
        self.assertIn(f"Exec={NATIVE_BINARY}", desktop)
        self.assertNotIn(str(self.destination), desktop)
        manifest = json.loads(Path(result["manifest"]).read_text())
        self.assertEqual(manifest["platform"], "linux")
        self.assertEqual(manifest["target"], "x86_64-unknown-linux-gnu")
        extracted_dir = self.root / "extracted review dir"
        app, verified = extract_native(
            archive,
            extracted_dir,
            expected_digest=result["sha256"],
            version="0.2.1",
            target="x86_64-unknown-linux-gnu",
            revision="1" * 40,
            rune_revision="2" * 40,
            runner=self.runner,
        )
        self.assertEqual(verified["revision"], "1" * 40)
        self.assertEqual((app / "bin" / NATIVE_BINARY).read_bytes(), self.binary.read_bytes())
        icon = "share/icons/hicolor/scalable/apps/fleetworks.svg"
        self.assertEqual((app / icon).read_bytes(), (self.resources / "fleetworks.svg").read_bytes())
        self.assertEqual([name for name in verified["files"] if name.endswith(".svg")], [icon])
        self.assertFalse(any(name.endswith(".icns") for name in verified["files"]))
        installed = app / "share/fleetworks/resources/datasets"
        self.assertEqual(json.loads((installed / DATASET_PINS).read_bytes()), self.dataset_pins)
        for pin in self.dataset_pins["datasets"].values():
            self.assertEqual((installed / pin["filename"]).stat().st_size, pin["size_bytes"])
            self.assertEqual(sha256(installed / pin["filename"]), pin["sha256"])

    def test_lfs_pointer_resolves_matching_media_and_partial_download_never_replaces_bundle(self):
        actor = self.dataset_pins["datasets"]["actor_catalog"]
        source = self.datasets / actor["filename"]
        content = source.read_bytes()
        source.write_text(
            f"version https://git-lfs.github.com/spec/v1\noid sha256:{actor['sha256']}\nsize {actor['size_bytes']}\n",
            encoding="ascii",
        )
        relative = "share/fleetworks/resources/datasets/" + actor["filename"]

        def opener(content):
            response = mock.MagicMock()
            response.__enter__.return_value = response
            response.status = 200
            response.geturl.return_value = actor["download_url"]
            response.headers = {"Content-Length": str(actor["size_bytes"])}
            response.read1.side_effect = io.BytesIO(content).read
            result = mock.Mock()
            result.open.return_value = response
            return result

        complete = opener(content)
        with mock.patch("fleetworks_candidate.urllib.request.build_opener", return_value=complete) as factory:
            result = self.pack()
        [handler] = factory.call_args.args
        self.assertIsNone(handler.redirect_request(None, None, 302, "", {}, "https://unexpected.test/data"))
        request = complete.open.call_args.args[0]
        self.assertEqual(request.full_url, actor["download_url"])
        self.assertIsNone(request.get_header("Authorization"))
        self.assertEqual((Path(result["app"]) / relative).read_bytes(), content)
        last_manifest = Path(result["manifest"]).read_bytes()

        for incorrect in (content[:-1], b"!" + content[1:]):
            with self.subTest(length=len(incorrect)), mock.patch(
                "fleetworks_candidate.urllib.request.build_opener", return_value=opener(incorrect),
            ), self.assertRaisesRegex(ValueError, "length or SHA-256 does not match"):
                self.pack()
            self.assertEqual((Path(result["app"]) / relative).read_bytes(), content)
            self.assertEqual(Path(result["manifest"]).read_bytes(), last_manifest)
            self.assertFalse(list(self.destination.glob(".fleetworks-stage-*")))

    def test_rejects_disallowed_linux_shared_libraries_and_unsafe_tar_members(self):
        def bad_lib(command, **_kwargs):
            return subprocess.CompletedProcess(
                command,
                0,
                " 0x0000000000000001 (NEEDED)             Shared library: [libssl.so.3]\n",
                "",
            )

        with self.assertRaisesRegex(ValueError, "Native Linux binary links disallowed library"):
            self.pack(runner=bad_lib)
        result = self.pack(archive=True)
        archive = Path(result["archive"])
        with tarfile.open(archive, "w:gz") as output:
            info = tarfile.TarInfo("../escape")
            payload = b"bad"
            info.size = len(payload)
            output.addfile(info, io.BytesIO(payload))
        digest = sha256(archive)
        archive.with_name(archive.name + ".sha256").write_text(checksum_line(archive, digest))
        with self.assertRaisesRegex(ValueError, "unsafe or unexpected path"):
            extract_native(
                archive,
                self.root / "bad-tar",
                expected_digest=digest,
                version="0.2.1",
                target="x86_64-unknown-linux-gnu",
                revision="1" * 40,
                rune_revision="2" * 40,
                runner=self.runner,
            )

    def test_elf_arch_and_linux_open_preflight_preserve_running_instance(self):
        self.assertEqual(elf_architecture(self.binary), 62)
        empty_icd = self.root / "empty-icd"
        empty_icd.mkdir()
        icd_dir = self.root / "vulkan-icd"
        icd_dir.mkdir()
        (icd_dir / "lvp_icd.json").write_text("{}")
        with mock.patch("fleetworks_candidate.shutil.which", return_value=None):
            with self.assertRaisesRegex(ValueError, "WAYLAND_DISPLAY or DISPLAY"):
                linux_runtime_preflight({}, vulkan_icd_dirs=[empty_icd])
            with self.assertRaisesRegex(ValueError, "Vulkan"):
                linux_runtime_preflight({"DISPLAY": ":0"}, vulkan_icd_dirs=[empty_icd])
        with self.assertRaisesRegex(ValueError, "Vulkan"):
            linux_runtime_preflight(
                {"DISPLAY": ":0"},
                vulkan_icd_dirs=[empty_icd],
                runner=lambda cmd, **_: subprocess.CompletedProcess(cmd, 1, "", "vulkaninfo unavailable"),
            )
        self.assertEqual(
            linux_runtime_preflight(
                {"WAYLAND_DISPLAY": "wayland-0"},
                vulkan_icd_dirs=[empty_icd],
                runner=lambda cmd, **_: subprocess.CompletedProcess(cmd, 0, "GPU0: llvmpipe", ""),
            ),
            {"display": "wayland", "dbus_session": False, "vulkan": True},
        )
        self.assertEqual(
            linux_runtime_preflight({"DISPLAY": ":0", "DBUS_SESSION_BUS_ADDRESS": "unix:path=/run/user/1000/bus"}, vulkan_icd_dirs=[icd_dir]),
            {"display": "x11", "dbus_session": True, "vulkan": True},
        )

        target = "x86_64-unknown-linux-gnu"
        info = SimpleNamespace(system="Linux", native_target=target)
        bundle = Path(self.pack()["app"])
        launched = []
        with mock.patch("sys.stderr", io.StringIO()), \
             mock.patch.dict(os.environ, {"DISPLAY": ":0"}, clear=True), \
             mock.patch("fleetworks_candidate.subprocess.Popen", side_effect=lambda cmd, **_kw: launched.append(cmd) or SimpleNamespace(pid=42)):
            response = open_native(
                bundle,
                info,
                target,
                runner=lambda cmd, **_: launched.append(cmd) or subprocess.CompletedProcess(cmd, 0, "", ""),
                preflight=lambda: {"display": "x11", "dbus_session": False, "vulkan": True},
            )
        self.assertIn("Launched Linux native executable in an isolated session", response)
        self.assertEqual(launched, [["ps", "-axo", "comm="], [str(bundle / "bin" / NATIVE_BINARY)]])
        launched.clear()
        with mock.patch("sys.stderr", io.StringIO()), \
             mock.patch.dict(os.environ, {"DISPLAY": ":0"}, clear=True), \
             mock.patch("fleetworks_candidate._run", return_value=""), \
             mock.patch("fleetworks_candidate.subprocess.Popen", side_effect=lambda cmd, **_kw: launched.append(cmd) or SimpleNamespace(pid=42)):
            open_native(
                bundle,
                info,
                target,
                preflight=lambda: {"display": "x11", "dbus_session": False, "vulkan": True},
            )
        self.assertEqual(launched, [[str(bundle / "bin" / NATIVE_BINARY)]])
        with mock.patch("sys.stderr", io.StringIO()), \
             mock.patch.dict(os.environ, {"DISPLAY": ":0", "FLEETWORKS_LOCAL_REVIEW_APPROVAL_SOCKET": "/tmp/s.sock"}, clear=True):
            with self.assertRaisesRegex(ValueError, "macOS-only"):
                open_native(
                    bundle,
                    info,
                    target,
                    runner=lambda cmd, **_: subprocess.CompletedProcess(cmd, 0, "", ""),
                    preflight=lambda: {"display": "x11", "dbus_session": False, "vulkan": True},
                )

    def test_linux_native_main_skips_xcode_checks(self):
        (self.root / "version.txt").write_text("0.2.1\n")
        (self.root / "Cargo.lock").write_text("lock\n")
        target = "x86_64-unknown-linux-gnu"
        info = SimpleNamespace(system="Linux", native_target=target)
        args = SimpleNamespace(
            command="build-native", target="host", profile="debug", open=False,
            agent=False, output=None, dry_run=False, revision=None, require_clean=False,
            resources=self.resources, minimum_macos=None, bundle_version=None,
            run_id=None, run_attempt="1", workflow="fixture", archive=False,
        )
        run_calls = []
        cargo = mock.Mock(return_value=json.dumps({
            "reason": "compiler-artifact",
            "target": {"name": NATIVE_BINARY, "kind": ["bin"]},
            "package_id": "path+file:///fixture/apps/fleetworks-desktop#0.2.1",
            "executable": str(self.binary),
        }) + "\n" + json.dumps({"reason": "build-finished", "success": True}))
        with mock.patch("sys.stderr", io.StringIO()), mock.patch("sys.stdout", io.StringIO()), \
             mock.patch.multiple(
                 "fleetworks_candidate",
                 ROOT=self.root,
                 detect=lambda: info,
                 resolve_native_target=lambda *_: target,
                 validate_toolchain=lambda *_: "1.95.0",
                 native_output=lambda *_: self.destination,
                 repository_identity=lambda **_: ("1" * 40, False),
                 locked_rune_revision=lambda: "2" * 40,
                 _run=lambda cmd, **kw: run_calls.append(cmd) or "",
                 _run_cargo=cargo,
                 package_native=lambda *_a, **_kw: {"app": str(self.destination / "Fleetworks-linux-x86_64"), "manifest": str(self.destination / "manifest.json"), "identity": {}},
             ):
            self.assertEqual(native_main(args), 0)
        self.assertEqual(run_calls, [["readelf", "--version"]])
        self.assertEqual(cargo.call_args.kwargs["timeout"], 3600)

    def test_companion_packaging_and_extraction_verify_macos_and_linux_archives(self):
        mac_bin = self.root / "mac-desktop"
        mac_bin.write_bytes(struct.pack("<8I", 0xFEEDFACF, 0x01000007, 3, 2, 0, 0, 0, 0) + b"native fixture")
        mac_bin.chmod(0o755)
        mac_comp = self.root / COMPANION_BINARY
        mac_comp.write_bytes(mac_bin.read_bytes())
        mac_comp.chmod(0o755)
        mac_res = self.root / "mac-resources"
        mac_res.mkdir()
        with (mac_res / "Info.plist").open("wb") as output:
            plistlib.dump({"CFBundleIdentifier": "dev.fleetworks.desktop", "LSMinimumSystemVersion": "13.0"}, output)
        mac_runner = lambda cmd, **_: subprocess.CompletedProcess(
            cmd, 0, f"{cmd[2]}:\n\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0)\n", ""
        )
        mac_pack, mac_digests, _ = fixture_inbox_pack(self, "x86_64-apple-darwin", worker=mac_bin)
        result = package_native(
            self.destination / "mac", mac_bin, mac_res,
            version="0.2.1", target="x86_64-apple-darwin", revision="1" * 40,
            profile="debug", rune_revision="2" * 40, toolchain="1.95.0", dirty=True,
            run_id="123", attempt="2", workflow="fixture", archive=True,
            companion_binary=mac_comp, inbox_pack_archive=mac_pack, inbox_pack_digests=mac_digests,
            runner=mac_runner,
        )
        manifest = result["identity"]
        self.assertEqual(manifest["companion"]["name"], COMPANION_BINARY)
        self.assertEqual(manifest["companion"]["relative_path"], f"Contents/MacOS/{COMPANION_BINARY}")
        self.assertEqual(manifest["companion"]["sha256"], sha256(mac_comp))
        app, verified = extract_native(
            result["archive"], self.root / "extracted-mac", expected_digest=result["sha256"],
            version="0.2.1", target="x86_64-apple-darwin", revision="1" * 40,
            rune_revision="2" * 40, profile="debug", runner=mac_runner,
        )
        self.assertTrue((app / "Contents/MacOS" / COMPANION_BINARY).is_file())
        self.assertEqual(verified["companion"]["sha256"], sha256(mac_comp))

        # Verify Linux tar.gz packaging & extraction of companion executable.
        linux_comp = self.root / "linux-comp"
        linux_comp.write_bytes(self.binary.read_bytes())
        linux_comp.chmod(0o755)
        linux_runner = lambda cmd, **_: subprocess.CompletedProcess(
            cmd, 0, "  0x0000000000000001 (NEEDED) Shared library: [libc.so.6]\n", ""
        )
        linux_pack, linux_digests, _ = fixture_inbox_pack(self, "x86_64-unknown-linux-gnu")
        linux_res = self.pack(
            companion_binary=linux_comp, archive=True,
            inbox_pack_archive=linux_pack, inbox_pack_digests=linux_digests,
            runner=linux_runner,
        )
        lapp, lmanifest = extract_native(
            linux_res["archive"], self.root / "extracted-linux", expected_digest=linux_res["sha256"],
            version="0.2.1", target="x86_64-unknown-linux-gnu", revision="1" * 40,
            rune_revision="2" * 40, profile="debug", runner=linux_runner,
        )
        self.assertTrue((lapp / "bin" / COMPANION_BINARY).is_file())
        self.assertEqual(lmanifest["companion"]["relative_path"], f"bin/{COMPANION_BINARY}")

    def test_cargo_companion_command_and_verify_engine_free_bounds(self):
        cmd = cargo_companion_command("aarch64-apple-darwin", "release", agent=True,
                                      implicit_host=True, features="embedded", no_default_features=True)
        self.assertIn(COMPANION_PACKAGE, cmd)
        self.assertIn("--no-default-features", cmd)
        self.assertEqual(cmd[-3:], ["--features", "embedded", "--release"])
        fake_msg = json.dumps({
            "reason": "compiler-artifact",
            "target": {"name": COMPANION_BINARY, "kind": ["bin"]},
            "package_id": "path+file:///repo/services/api-host#0.2.1",
            "executable": "/tmp/argos-api-host",
        }) + "\n" + json.dumps({"reason": "build-finished", "success": True})
        self.assertEqual(
            cargo_executable(fake_msg, name=COMPANION_BINARY, package=COMPANION_PACKAGE),
            Path("/tmp/argos-api-host"),
        )

        def clean_runner(command, **_kw):
            if "--invert" in command:
                return subprocess.CompletedProcess(command, 0, "0rusqlite v0.41.1\n1fleetworks-jobs v0.2.1\n1fleetworks-migration v1.0.0\n", "")
            output = "fleetworks-contracts v0.2.1\ntokio v1.53.3\n"
            if COMPANION_PACKAGE in command:
                output += "fleetworks-search-index v0.2.1\ntantivy v0.27.0\n"
            return subprocess.CompletedProcess(command, 0, output, "")

        summary = verify_engine_free(self.root, runner=clean_runner)
        self.assertTrue(summary["client_engine_free"])
        self.assertEqual(summary["rusqlite_parents"], ["fleetworks-jobs", "fleetworks-migration"])

        def leaky_client_runner(command, **_kw):
            return subprocess.CompletedProcess(command, 0, "fleetworks-desktop v0.2.1\nsurrealdb v3.3.4\n", "")

        with self.assertRaisesRegex(ValueError, "Engine-free native crates"):
            verify_engine_free(self.root, runner=leaky_client_runner)

        def missing_embedded_search_runner(command, **kw):
            if COMPANION_PACKAGE in command and "--no-default-features" in command:
                return subprocess.CompletedProcess(command, 0, "argos-api-host v0.2.1\n", "")
            return clean_runner(command, **kw)

        with self.assertRaisesRegex(ValueError, "Embedded companion .* lacks local actor search"):
            verify_engine_free(self.root, runner=missing_embedded_search_runner)

        def leaky_sqlite_runner(command, **_kw):
            if "--invert" in command:
                return subprocess.CompletedProcess(command, 0, "0rusqlite v0.41.1\n1argos-osint-api v0.2.1\n", "")
            return clean_runner(command, **_kw)

        with self.assertRaisesRegex(ValueError, "fleetworks-jobs"):
            verify_engine_free(self.root, runner=leaky_sqlite_runner)

    def test_strips_debug_sections_updates_companion_digest_and_enforces_size_limits(self):
        self.assertEqual(MAX_NATIVE_UNPACKED_BYTES, 1024 * 1024 * 1024)
        self.assertEqual(MAX_NATIVE_ARCHIVE_BYTES, 512 * 1024 * 1024)
        mac_bin = self.root / "strip-mac-bin"
        mac_bin.write_bytes(struct.pack("<8I", 0xFEEDFACF, 0x01000007, 3, 2, 0, 0, 0, 0) + b"payloadDEBUG_DATA")
        mac_bin.chmod(0o755)
        mac_comp = self.root / f"{COMPANION_BINARY}-strip"
        mac_comp.write_bytes(mac_bin.read_bytes() + b"_MORE_DEBUG")
        mac_comp.chmod(0o755)
        mac_res = self.root / "strip-mac-res"
        mac_res.mkdir()
        with (mac_res / "Info.plist").open("wb") as output:
            plistlib.dump({"CFBundleIdentifier": "dev.fleetworks.desktop", "LSMinimumSystemVersion": "13.0"}, output)

        strip_calls = []

        def stripping_runner(cmd, **_kwargs):
            if cmd[:2] == ["strip", "-S"]:
                strip_calls.append(cmd)
                staged = Path(cmd[2])
                staged.write_bytes(staged.read_bytes()[:40])
                return subprocess.CompletedProcess(cmd, 0, "", "")
            return subprocess.CompletedProcess(
                cmd, 0, f"{cmd[2]}:\n\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0)\n", ""
            )

        pack, digests, _ = fixture_inbox_pack(self, "x86_64-apple-darwin", worker=mac_bin)
        res = package_native(
            self.destination / "stripped-mac", mac_bin, mac_res,
            version="0.2.1", target="x86_64-apple-darwin", revision="1" * 40,
            profile="debug", rune_revision="2" * 40, toolchain="1.95.0", dirty=True,
            archive=True, companion_binary=mac_comp, runner=stripping_runner,
            inbox_pack_archive=pack, inbox_pack_digests=digests,
        )
        self.assertEqual(len(strip_calls), 2)
        self.assertEqual(res["executable_bytes"], 40)
        self.assertEqual(res["companion_bytes"], 40)
        self.assertLess(res["executable_bytes"], mac_bin.stat().st_size)
        self.assertLess(res["companion_bytes"], mac_comp.stat().st_size)
        staged_comp = Path(res["companion"])
        self.assertEqual(res["identity"]["companion"]["sha256"], sha256(staged_comp))
        self.assertNotEqual(res["identity"]["companion"]["sha256"], sha256(mac_comp))
        self.assertGreater(res["unpacked_bytes"], 0)
        self.assertGreater(res["archive_bytes"], 0)

        with mock.patch("fleetworks_candidate.MAX_NATIVE_UNPACKED_BYTES", 10):
            with self.assertRaisesRegex(ValueError, "1 GiB unpacked limit"):
                package_native(
                    self.destination / "too-big-unpacked", mac_bin, mac_res,
                    version="0.2.1", target="x86_64-apple-darwin", revision="1" * 40,
                    profile="debug", rune_revision="2" * 40, toolchain="1.95.0", dirty=True,
                    runner=stripping_runner,
                )

        with mock.patch("fleetworks_candidate.MAX_NATIVE_ARCHIVE_BYTES", 10):
            with self.assertRaisesRegex(ValueError, "512 MiB compressed limit"):
                package_native(
                    self.destination / "too-big-archive", mac_bin, mac_res,
                    version="0.2.1", target="x86_64-apple-darwin", revision="1" * 40,
                    profile="debug", rune_revision="2" * 40, toolchain="1.95.0", dirty=True,
                    archive=True, runner=stripping_runner,
                )

    def test_diagnostic_foreground_launch_captures_early_crash_and_healthy_probe(self):
        bundle = Path(self.pack()["app"])
        info = SimpleNamespace(system="Linux", native_target="x86_64-unknown-linux-gnu")

        class FakeProc:
            def __init__(self, rc, err_data=b"", out_data=b"", exit_after=None, later_rc=None):
                self.pid = 777
                self._rc = rc
                self._later_rc = later_rc
                self._exit_at = None if exit_after is None else time.monotonic() + exit_after
                self.stdout = io.BytesIO(out_data)
                self.stderr = io.BytesIO(err_data)

            def poll(self):
                if self._exit_at is not None and time.monotonic() >= self._exit_at:
                    return self._later_rc
                return self._rc

        popen_cmds = []

        def fail_popen(cmd, **_kwargs):
            popen_cmds.append(cmd)
            return FakeProc(
                101,
                err_data=b"early_crash_marker: Authorization: Bearer topsecret-abc password=hunter2\n",
                out_data=b"api_token=tok_xyz_999\n",
            )

        def launch(popen):
            return open_native(
                bundle, info, "x86_64-unknown-linux-gnu",
                diagnostic=True, startup_probe_seconds=0.01,
                runner=lambda cmd, **_: subprocess.CompletedProcess(cmd, 0, "", ""),
                preflight=lambda: {"display": "x11", "dbus_session": False, "vulkan": True},
                popen=popen,
            )

        early_stderr = io.StringIO()
        with mock.patch("sys.stderr", early_stderr), \
             mock.patch.dict(os.environ, {"DISPLAY": ":0"}, clear=True):
            with self.assertRaises(ValueError) as early_ctx:
                launch(fail_popen)
        err_msg = str(early_ctx.exception)
        self.assertIn("early_crash_marker", err_msg)
        self.assertIn("process_started=true", err_msg)
        self.assertIn("window_readiness_observed=false", err_msg)
        for secret in ("topsecret-abc", "hunter2", "tok_xyz_999"):
            self.assertNotIn(secret, err_msg)
            self.assertNotIn(secret, early_stderr.getvalue())
        self.assertIn("[REDACTED]", err_msg)
        self.assertEqual(popen_cmds, [[str(bundle / "bin" / NATIVE_BINARY), "--diagnostic"]])

        healthy_stderr = io.StringIO()
        with mock.patch("sys.stderr", healthy_stderr), \
             mock.patch.dict(os.environ, {"DISPLAY": ":0"}, clear=True):
            healthy = launch(lambda *_a, **_kw: FakeProc(None, exit_after=0.2, later_rc=0))
            clean_exit = launch(lambda *_a, **_kw: FakeProc(0, err_data=b"diagnostic ok Bearer secret-clean\n"))
            with self.assertRaisesRegex(ValueError, "process_started=false, window_readiness_observed=false"):
                launch(mock.Mock(side_effect=OSError("exec format error")))
        self.assertIn("still running (process_started=true, pid=777", healthy_stderr.getvalue())
        self.assertIn("exited after startup (0; process_started=true, pid=777", healthy)
        self.assertIn("window_readiness_observed=false", healthy)
        self.assertIn("exited cleanly (0", clean_exit)
        self.assertIn("process_started=true", clean_exit)
        self.assertIn("window_readiness_observed=false", clean_exit)
        self.assertNotIn("secret-clean", clean_exit)
        self.assertNotIn("secret-clean", healthy_stderr.getvalue())
        self.assertIn("[REDACTED]", clean_exit)

    def test_diagnostic_launch_real_child_cannot_stall_persists_nothing_and_reports_late_failure(self):
        from fleetworks_candidate import _diagnostic_foreground_launch

        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            child = tmp / "chatty-child"
            # ~320 KiB of stdout (past any pipe buffer and the echo limit) carrying a synthetic
            # credential, then a late error after the startup probe window.
            child.write_text(
                f"#!{sys.executable}\n"
                "import sys, time\n"
                "for _ in range(4000):\n"
                "    sys.stdout.write('line api_token=synthetic-cred-123 ' + 'x' * 40 + '\\n')\n"
                "sys.stdout.flush()\n"
                "sys.stderr.write('started Authorization: Bearer synthetic-bearer-456\\n')\n"
                "sys.stderr.flush()\n"
                "time.sleep(0.6)\n"
                "sys.stderr.write('late_failure_marker password=synthetic-pass-789\\n')\n"
                "sys.stderr.flush()\n"
                "sys.exit(3)\n"
            )
            child.chmod(0o755)
            sink = io.StringIO()
            started = time.monotonic()
            with mock.patch("sys.stderr", io.StringIO()) as progress:
                with self.assertRaises(ValueError) as ctx:
                    _diagnostic_foreground_launch(
                        child, tmp, startup_probe_seconds=0.3, sink=sink, echo_limit=4096,
                        supervise_seconds=20,
                    )
            self.assertLess(time.monotonic() - started, 15)
            message = str(ctx.exception)
            self.assertIn("failed after startup (3", message)
            self.assertIn("late_failure_marker", message)
            self.assertIn("still running", progress.getvalue())
            self.assertIn("output above diagnostic limit", sink.getvalue())
            self.assertLessEqual(len(sink.getvalue()), 3 * 4096 + 512)
            for secret in ("synthetic-cred-123", "synthetic-bearer-456", "synthetic-pass-789"):
                self.assertNotIn(secret, message)
                self.assertNotIn(secret, sink.getvalue())
            # No diagnostic files are written anywhere under the launch directory.
            self.assertEqual(sorted(p.name for p in tmp.iterdir()), ["chatty-child"])

    def test_diagnostic_launch_reports_still_running_when_supervision_window_ends(self):
        from fleetworks_candidate import _diagnostic_foreground_launch

        class Proc:
            pid = 42
            stdout = io.BytesIO(b"")
            stderr = io.BytesIO(b"")

            def poll(self):
                return None

        with mock.patch("sys.stderr", io.StringIO()):
            message = _diagnostic_foreground_launch(
                Path("bin"), ".", startup_probe_seconds=0.0, sink=io.StringIO(),
                popen=lambda *_a, **_kw: Proc(), supervise_seconds=0.0,
            )
        self.assertIn("still running (process_started=true, pid=42", message)
        self.assertIn("not GUI readiness", message)

    def test_redacted_drain_discards_oversized_line_so_split_credential_never_leaks(self):
        from fleetworks_candidate import DIAGNOSTIC_LINE_LIMIT, _RedactedDrain

        # The label ends just before the read boundary; the value falls in the next fragment.
        label = "api_token="
        padding = "x" * (DIAGNOSTIC_LINE_LIMIT - len(label))
        data = (padding + label + "synthetic-split-cred " + "y" * (2 * DIAGNOSTIC_LINE_LIMIT) + "\n"
                + "after token=synthetic-next-cred\n").encode()
        sink = io.StringIO()
        drain = _RedactedDrain(io.BytesIO(data), "stdout", sink, 10 * DIAGNOSTIC_LINE_LIMIT, 64 * 1024)
        drain.join(5.0)
        for text in (sink.getvalue(), drain.tail()):
            self.assertNotIn("synthetic-split-cred", text)
            self.assertNotIn("synthetic-next-cred", text)
            self.assertIn(f"line over {DIAGNOSTIC_LINE_LIMIT} bytes discarded", text)
            # The line after the oversized one is still read whole and redacted.
            self.assertIn("after token=[REDACTED]", text)

    def test_redacted_drain_keeps_reading_after_sink_error(self):
        from fleetworks_candidate import _RedactedDrain

        class BrokenSink:
            writes = 0

            def write(self, _text):
                BrokenSink.writes += 1
                raise BrokenPipeError("sink closed")

            def flush(self):
                pass

        lines = [f"line {i}\n" for i in range(200)] + ["final_marker\n"]
        stream = io.BytesIO("".join(lines).encode())
        drain = _RedactedDrain(stream, "stderr", BrokenSink(), 1 << 20, 1 << 20)
        drain.join(5.0)
        self.assertTrue(drain.sink_failed)
        self.assertEqual(BrokenSink.writes, 1)
        self.assertEqual(stream.read(), b"")
        self.assertIn("final_marker", drain.tail())

if __name__ == "__main__":
    unittest.main()
