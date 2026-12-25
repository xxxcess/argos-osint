"""Exercise selector activation without invoking package executables."""

import fcntl
import hashlib
import json
import os
from pathlib import Path
import platform
import tempfile
import unittest
from unittest import mock
import zipfile

import fleetworks_linux_installer as installer


@unittest.skipUnless(platform.system() == "Linux" and platform.machine() == "x86_64",
                     "Linux x86_64 installer")
class LinuxInstallerTests(unittest.TestCase):
    def setUp(self):
        work = self.enterContext(tempfile.TemporaryDirectory())
        self.work = Path(work)
        self.data = self.work / "data"
        self.root = self.data / "Fleetworks/applications/venture"
        self.current = self.root / "current"
        self.desktop = self.data / "applications" / Path(installer.SHORTCUT).name
        self.enterContext(mock.patch.object(os, "geteuid", return_value=max(os.getuid(), 1)))
        self.package_index = 0

    def package(self, version, executable, *, target=installer.LINUX_TARGET):
        self.package_index += 1
        path = self.work / f"venture-{self.package_index}.run"
        payload = {
            installer.BINARY: executable,
            installer.ICON: b"<svg />",
            installer.SHORTCUT: b"[Desktop Entry]\nExec=fleetworks-desktop\nIcon=fleetworks-desktop\n",
        }
        receipt = {
            "product": "venture",
            "target": target,
            "version": version,
            "files": {
                name: {
                    "bytes": len(contents),
                    "mode": "0o755" if name == installer.BINARY else "0o644",
                    "sha256": hashlib.sha256(contents).hexdigest(),
                }
                for name, contents in payload.items()
            },
        }
        with zipfile.ZipFile(path, "w") as archive:
            archive.writestr("inventory.json", json.dumps(receipt))
            for name, contents in payload.items():
                archive.writestr(name, contents)
        return path

    def install(self, package):
        installer.install(package, self.data)

    def test_current_switch_keeps_previous_release_and_refuses_downgrade(self):
        previous = self.package("1.2.9", b"Previous")
        current = self.package("1.2.10", b"Current")
        self.install(previous)
        previous_path = self.current.resolve()
        self.install(current)
        active = self.current.resolve()
        with self.assertRaisesRegex(OSError, "downgrade"):
            self.install(previous)
        self.install(current)
        self.assertEqual(self.current.resolve(), active)
        self.assertEqual((self.current / installer.BINARY).read_bytes(), b"Current")
        self.assertEqual((previous_path / installer.BINARY).read_bytes(), b"Previous")
        self.assertIn(f'Exec="{self.current / installer.BINARY}"', self.desktop.read_text())

    def test_reinstall_writes_only_shortcut_and_still_checks_archive_bytes(self):
        package = self.package("1.2.3", b"installed")
        self.install(package)
        selected = self.current.readlink()
        self.desktop.unlink()
        original = installer._stage_files

        def check(archive, stage, receipt, *, reinstall):
            self.assertTrue(reinstall)
            original(archive, stage, receipt, reinstall=reinstall)
            files = {str(p.relative_to(stage)) for p in stage.rglob("*") if p.is_file()}
            self.assertEqual(files, {installer.SHORTCUT})

        with mock.patch.object(installer, "_stage_files", check):
            self.install(package)
        self.assertTrue(self.desktop.is_file())
        damaged = self.work / "damaged.run"
        with zipfile.ZipFile(package) as source, zipfile.ZipFile(damaged, "w") as dest:
            for name in source.namelist():
                dest.writestr(name, b"corrupted" if name == installer.BINARY else source.read(name))
        with self.assertRaisesRegex(ValueError, "damaged"):
            self.install(damaged)
        self.assertEqual(self.current.readlink(), selected)
        self.assertEqual((self.current / installer.BINARY).read_bytes(), b"installed")

    def test_missing_release_during_reinstall_never_activates_partial_stage(self):
        package = self.package("1.2.3", b"installed")
        self.install(package)
        release = self.current.resolve()
        self.current.unlink()
        original = installer._stage_files

        def move(*args, **kwargs):
            original(*args, **kwargs)
            release.rename(self.work / "moved")

        with mock.patch.object(installer, "_stage_files", move):
            with self.assertRaisesRegex(OSError, "disappeared"):
                self.install(package)
        self.assertFalse(release.exists())
        self.assertFalse(self.current.is_symlink())

    def test_exclusive_activation_respects_shared_running_lock(self):
        self.install(self.package("1.0.0", b"Old"))
        old = self.current.readlink()
        update = self.package("1.1.0", b"New")
        with (self.root / "running.lock").open("rb") as active:
            fcntl.flock(active, fcntl.LOCK_SH | fcntl.LOCK_NB)
            with self.assertRaisesRegex(OSError, "Close Venture"):
                self.install(update)
            self.assertEqual(self.current.readlink(), old)
        self.install(update)
        self.assertEqual((self.current / installer.BINARY).read_bytes(), b"New")

    def test_refuse_changed_bytes_and_release_channel(self):
        self.install(self.package("1.0.0", b"Old"))
        old = self.current.readlink()
        with self.assertRaisesRegex(OSError, "Different bytes"):
            self.install(self.package("1.0.0", b"Replacement"))
        with self.assertRaisesRegex(OSError, "release channel"):
            self.install(self.package(f"1.1.0-dev.1.g{'a' * 40}", b"New"))
        self.assertEqual(self.current.readlink(), old)

    def test_refuse_managed_selector_and_foreign_shortcut(self):
        self.root.mkdir(parents=True, mode=0o700)
        managed_release = self.root / "release-from-updater"
        self.current.symlink_to(managed_release)
        package = self.package("1.0.0", b"New")
        with self.assertRaisesRegex(OSError, "owns the Venture selector"):
            self.install(package)
        self.assertEqual(self.current.readlink(), managed_release)
        self.current.unlink()
        self.desktop.parent.mkdir(exist_ok=True)
        original = "[Desktop Entry]\nExec=/usr/bin/fleetworks-desktop\n"
        self.desktop.write_text(original)
        with self.assertRaisesRegex(OSError, "owns the Venture shortcut"):
            self.install(package)
        self.assertEqual(self.desktop.read_text(), original)
        self.assertFalse(self.current.is_symlink())

    def test_refuse_wrong_target_before_activation(self):
        package = self.package("1.0.0", b"Wrong target", target="aarch64-apple-darwin")
        with self.assertRaisesRegex(ValueError, "does not match Linux"):
            self.install(package)
        self.assertFalse(self.current.is_symlink())

    def test_nightly_sequence_uses_numeric_precedence(self):
        old = installer.version_order(f"1.0.0-nightly.9.g{'a' * 40}")
        newer = installer.version_order(f"1.0.0-nightly.10.g{'b' * 40}")
        moved_tag = installer.version_order(f"1.0.0-nightly.10.g{'c' * 40}")
        self.assertLess(old, newer)
        self.assertEqual(newer, moved_tag)
