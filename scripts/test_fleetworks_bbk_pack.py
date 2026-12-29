"""Offline tests for the stopped-workspace BBK pack operator CLI."""

import argparse
from contextlib import redirect_stderr, redirect_stdout
import fcntl
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

import fleetworks_bbk_pack as pack


REVISION = "1" * 40
WEIGHTS = b"synthetic checkpoint used only in tests"


class BbkPackTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.state = self.root / "state"
        self.state.mkdir(mode=0o700)
        self.models = self.state / "models"
        self.models.mkdir(mode=0o700)
        self.unrelated = self.models / "assistant"
        self.unrelated.write_bytes(b"unrelated workspace asset")
        self.model = self.models / "bbk"
        self.source = self.root / "workstation-models"
        self.downloaded_pack = self.source / "models/bbk"
        self.downloaded_pack.mkdir(parents=True)
        for name in pack.PACK_FILES:
            (self.downloaded_pack / name).write_bytes(WEIGHTS if name == pack.CHECKPOINT else b"fixture")
        self.manifest = {"source": REVISION, "model": "Fleetworks MoE", "checkpoint": pack.CHECKPOINT,
                         "checkpoint_sha256": pack.sha256_bytes(WEIGHTS), "checkpoint_version": 1}
        (self.downloaded_pack / "manifest.json").write_text(json.dumps(self.manifest), encoding="utf-8")
        sums = "".join(f"{pack.sha256_bytes((self.downloaded_pack / name).read_bytes())}  models/bbk/{name}\n"
                       for name in pack.PACK_FILES)
        (self.source / pack.PACK_SUMS).write_text(sums, encoding="utf-8")
        self.sums_sha256 = pack.sha256_bytes(sums.encode("utf-8"))
        self.venv = self.root / "venv"
        (self.venv / "bin").mkdir(parents=True)
        (self.venv / "pyvenv.cfg").write_bytes(b"fixture")
        python = self.venv / "bin/python"
        python.write_bytes(b"fixture interpreter")
        python.chmod(0o700)

    def args(self, action, **overrides):
        return argparse.Namespace(action=action, **{
            "state_root": self.state, "workstation_models": self.source, "revision": REVISION,
            "pack_sums_sha256": self.sums_sha256, "cpu_venv": self.venv, **overrides,
        })

    def probe(self, command, directory):
        self.assertEqual(directory.stat().st_mode & 0o777, 0o700)
        if "-c" in command:
            self.assertIn("import json, sys, torch", command[-1])
            reply = [str(self.venv), "2.8.0+cpu", None, None]
        else:
            checkpoint = Path(command[command.index("--checkpoint") + 1])
            python = Path(command[0])
            self.assertEqual(python.resolve(), (self.venv / "bin/python").resolve())
            self.assertEqual(checkpoint.read_bytes(), WEIGHTS)
            self.assertTrue(checkpoint.is_relative_to(self.models))
            reply = {"ready": True, "variant": pack.WORKER_VARIANT, "version": 1}
        return subprocess.CompletedProcess(command, 0, json.dumps(reply), "")

    def install(self):
        with mock.patch.object(pack, "cpu_probe", side_effect=self.probe):
            return pack.run(self.args("install"))

    def test_cli_install_verify_and_remove_preserve_other_workspace_files(self):
        pin_args = ["--revision", REVISION, "--pack-sums-sha256", self.sums_sha256]
        base = ["--state-root", str(self.state)]
        with mock.patch.object(pack, "cpu_probe", side_effect=self.probe) as probe:
            for arguments, expected in [
                (base + ["install", "--workstation-models", str(self.source), "--cpu-venv", str(self.venv)]
                 + pin_args, "installed"),
                (base + ["verify"] + pin_args, "verified"),
                (base + ["remove"], "removed"),
                (base + ["remove"], "absent"),
            ]:
                with self.subTest(expected=expected), redirect_stdout(io.StringIO()) as output:
                    self.assertEqual(pack.main(arguments), 0)
                    self.assertEqual(json.loads(output.getvalue())["status"], expected)
        self.assertEqual(probe.call_count, 4)
        self.assertFalse(self.model.exists())
        self.assertEqual(self.unrelated.read_bytes(), b"unrelated workspace asset")
        self.assertEqual((self.downloaded_pack / pack.CHECKPOINT).read_bytes(), WEIGHTS)
        self.assertTrue((self.venv / "bin/python").is_file())

    def declare_publisher(self, *, pin=True, digest=None):
        publisher = self.downloaded_pack / pack.TELEMETRY
        publisher.write_bytes(b"optional telemetry fixture")
        self.manifest["cloud_telemetry_sha256"] = digest or pack.sha256_bytes(publisher.read_bytes())
        (self.downloaded_pack / "manifest.json").write_text(json.dumps(self.manifest), encoding="utf-8")
        names = (*pack.PACK_FILES, pack.TELEMETRY) if pin else pack.PACK_FILES
        sums = "".join(f"{pack.sha256_bytes((self.downloaded_pack / name).read_bytes())}  models/bbk/{name}\n"
                       for name in names)
        (self.source / pack.PACK_SUMS).write_text(sums, encoding="utf-8")
        self.sums_sha256 = pack.sha256_bytes(sums.encode("utf-8"))
        return publisher

    def test_pinned_publisher_installs_and_verifies_with_the_worker(self):
        publisher = self.declare_publisher()
        self.assertEqual(self.install()["schema_version"], 2)
        installed = self.model / pack.TELEMETRY
        self.assertEqual(installed.read_bytes(), publisher.read_bytes())
        self.assertEqual(installed.stat().st_mode & 0o777, 0o600)
        with mock.patch.object(pack, "cpu_probe", side_effect=self.probe):
            self.assertEqual(pack.run(self.args("verify"))["status"], "verified")
        installed.write_bytes(b"changed after installation")
        with self.assertRaisesRegex(ValueError, "telemetry SHA-256 mismatch"):
            pack.run(self.args("verify"))
        self.assertEqual(pack.run(self.args("remove"))["status"], "removed")

    def test_legacy_packs_cannot_adopt_unpinned_telemetry(self):
        extra = self.downloaded_pack / pack.TELEMETRY
        extra.write_bytes(b"unverified")
        with self.assertRaisesRegex(ValueError, "Undeclared"):
            self.install()
        extra.unlink()
        self.assertEqual(self.install()["schema_version"], 1)
        unexpected = self.model / pack.TELEMETRY
        pack.write_private(unexpected, b"unmanaged file")
        for action in ("verify", "remove"):
            with self.assertRaisesRegex(ValueError, "unexpected files"):
                pack.run(self.args(action))
        self.assertTrue(unexpected.exists())

    def test_publisher_requires_both_pins_and_a_regular_file_before_execution(self):
        with mock.patch.object(pack, "cpu_probe") as probe:
            for fields in ({"pin": False}, {"digest": "0" * 64}):
                self.declare_publisher(**fields)
                with self.assertRaisesRegex(ValueError, "telemetry SHA-256 mismatch"):
                    pack.run(self.args("install"))
            path = self.declare_publisher()
            path.unlink()
            with self.assertRaisesRegex(ValueError, "Missing regular"):
                pack.run(self.args("install"))
            path.symlink_to(self.downloaded_pack / "features.py")
            with self.assertRaisesRegex(ValueError, "symlink"):
                pack.run(self.args("install"))
            probe.assert_not_called()

    def test_busy_workspace_rejects_all_actions_without_taking_ownership(self):
        lock = self.state / pack.STATE_LOCK
        lock.write_bytes(b"old PID\n")
        lock.chmod(0o600)
        with lock.open("r+b") as companion_lock:
            fcntl.flock(companion_lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            for action in ("install", "verify", "remove"):
                with self.subTest(action=action), self.assertRaisesRegex(ValueError, "Stop the Embedded"):
                    pack.run(self.args(action))
        self.assertEqual(lock.read_bytes(), b"old PID\n")
        self.assertFalse(self.model.exists())

    def test_rejects_symlink_lock_and_models_directory(self):
        outside = self.root / "outside"
        outside.write_bytes(b"outside")
        lock = self.state / pack.STATE_LOCK
        lock.symlink_to(outside)
        with self.assertRaises(OSError):
            pack.run(self.args("remove"))
        self.assertEqual(outside.read_bytes(), b"outside")
        lock.unlink()
        renamed = self.root / "models-outside"
        self.models.rename(renamed)
        self.models.symlink_to(renamed, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "safely owned directory"):
            pack.run(self.args("install"))
        self.assertFalse((renamed / "bbk").exists())

    def test_refuses_to_overwrite_or_remove_unmanaged_pack(self):
        self.model.mkdir(mode=0o700)
        legacy = self.model / "imitated.pt"
        legacy.write_bytes(b"user-managed legacy checkpoint")
        for action in ("install", "remove"):
            with self.subTest(action=action), self.assertRaisesRegex(ValueError, "unmanaged"):
                pack.run(self.args(action))
        self.assertEqual(legacy.read_bytes(), b"user-managed legacy checkpoint")

    def test_install_rejects_tampered_code_and_bad_worker_handshake_before_publication(self):
        runner = self.downloaded_pack / "runner.py"
        runner.write_bytes(b"tampered worker")
        with mock.patch.object(pack, "cpu_probe") as probe:
            with self.assertRaisesRegex(ValueError, "SHA-256 mismatch: runner.py"):
                pack.run(self.args("install"))
            probe.assert_not_called()
        runner.write_bytes(b"fixture")

        def wrong_protocol(command, directory):
            if "-c" in command:
                return self.probe(command, directory)
            return subprocess.CompletedProcess(command, 0, '{"ready":true,"variant":"wrong","version":1}', "")

        with mock.patch.object(pack, "cpu_probe", side_effect=wrong_protocol):
            with self.assertRaisesRegex(ValueError, "readiness does not match"):
                pack.run(self.args("install"))
        self.assertFalse(self.model.exists())
        self.assertEqual(set(self.models.iterdir()), {self.unrelated})

    def test_install_rejects_wrong_venv_and_gpu_pytorch(self):
        for prefix, cuda, hip in [(str(self.root), None, None),
                                  (str(self.venv), "12.8", None), (str(self.venv), None, "6.4")]:
            result = subprocess.CompletedProcess([], 0, json.dumps([prefix, "2.8.0", cuda, hip]), "")
            with self.subTest(prefix=prefix, cuda=cuda, hip=hip), \
                    mock.patch.object(pack, "cpu_probe", return_value=result):
                with self.assertRaisesRegex(ValueError, "Expected CPU PyTorch"):
                    pack.run(self.args("install"))
        self.assertFalse(self.model.exists())

    def test_identical_retry_reverifies_but_a_different_pin_does_not_replace(self):
        first = self.install()
        identity = (self.model / pack.CHECKPOINT).stat().st_ino
        second = self.install()
        self.assertEqual((first["status"], second["status"]), ("installed", "already_installed"))
        with self.assertRaisesRegex(ValueError, "before installing a different pack"):
            pack.run(self.args("install", pack_sums_sha256="0" * 64))
        self.assertEqual((self.model / pack.CHECKPOINT).stat().st_ino, identity)

    def test_verify_detects_modified_pack_and_remove_preserves_unexpected_files(self):
        self.install()
        (self.model / pack.CHECKPOINT).write_bytes(b"corrupt")
        with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
            pack.run(self.args("verify"))
        notes = self.model / "notes.txt"
        notes.write_bytes(b"owner notes")
        with self.assertRaisesRegex(ValueError, "unexpected files"):
            pack.run(self.args("remove"))
        self.assertEqual(notes.read_bytes(), b"owner notes")
        notes.unlink()
        self.assertEqual(pack.run(self.args("remove"))["status"], "removed")

    def test_cli_fails_closed_with_nonzero_status_for_wrong_revision(self):
        command = ["--state-root", str(self.state), "install", "--revision", "2" * 40,
                   "--pack-sums-sha256", self.sums_sha256, "--workstation-models", str(self.source),
                   "--cpu-venv", str(self.venv)]
        with redirect_stderr(io.StringIO()) as errors:
            self.assertEqual(pack.main(command), 1)
            self.assertIn("source revision mismatch", errors.getvalue())
        self.assertFalse(self.model.exists())


if __name__ == "__main__":
    unittest.main()
