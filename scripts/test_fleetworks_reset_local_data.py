"""Offline tests for fleetworks_reset_local_data.py inside temporary profiles."""

from contextlib import redirect_stderr, redirect_stdout
import fcntl
from io import StringIO
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import fleetworks_reset_local_data as reset_data


class ResetLocalDataTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="fleetworks-reset-local-data-")
        self.addCleanup(temporary.cleanup)
        self.profile = Path(temporary.name).resolve()
        self.state = self.profile / reset_data.STATE_PATH
        self.state.mkdir(parents=True, mode=0o700)
        for parent in (self.profile / ".fleetworks", self.profile / ".fleetworks" / "local-backend"):
            parent.chmod(0o700)
        self.settings = self.state / "qa-pack.json"
        self.settings.write_text('{"root":"/tmp/pack"}\n')
        self.settings.chmod(0o600)
        for name in reset_data.DATA_DIRECTORIES:
            folder = self.state / name
            folder.mkdir(mode=0o700)
            (folder / "fixture.dat").write_text(f"{name}-data\n")

    def run_cli(self, *extra_args):
        stdout = StringIO()
        stderr = StringIO()
        argv = ["fleetworks_reset_local_data.py", "--profile-dir", str(self.profile), *extra_args]
        with patch.object(sys, "argv", argv), redirect_stdout(stdout), redirect_stderr(stderr):
            code = reset_data.main()
        return code, stdout.getvalue(), stderr.getvalue()

    def test_dry_run_lists_data_directories_without_removing_anything(self):
        code, stdout, stderr = self.run_cli()
        self.assertEqual(code, 0, stderr)
        self.assertEqual(stderr, "")
        for name in reset_data.DATA_DIRECTORIES:
            self.assertIn(f"  {name}/", stdout)
            self.assertTrue((self.state / name / "fixture.dat").is_file())
        self.assertIn("--apply", stdout)
        self.assertTrue(self.settings.is_file())

    def test_active_flock_refuses_apply_and_preserves_all_data(self):
        lock_path = self.state / reset_data.BACKEND_LOCK
        fd = os.open(lock_path, os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
        self.addCleanup(os.close, fd)
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)

        code, _stdout, stderr = self.run_cli("--apply")
        self.assertEqual(code, 1)
        self.assertIn("running", stderr.lower())
        for name in reset_data.DATA_DIRECTORIES:
            self.assertTrue((self.state / name / "fixture.dat").is_file())
        self.assertTrue(self.settings.is_file())

    def test_apply_safely_removes_data_and_stale_staging_while_keeping_settings(self):
        stale = self.state / reset_data.STAGING
        stale.mkdir(mode=0o700)
        (stale / "jobs").mkdir(mode=0o700)
        (stale / "jobs" / "interrupted.dat").write_text("stale\n")

        code, stdout, stderr = self.run_cli("--apply")
        self.assertEqual(code, 0, stderr)
        self.assertEqual(stderr, "")
        self.assertIn("cleared", stdout.lower())
        for name in (*reset_data.DATA_DIRECTORIES, reset_data.STAGING):
            self.assertFalse((self.state / name).exists())
        self.assertEqual(self.settings.read_text(), '{"root":"/tmp/pack"}\n')

        code, stdout, stderr = self.run_cli()
        self.assertEqual(code, 0, stderr)
        self.assertIn("no data to clear", stdout.lower())


if __name__ == "__main__":
    unittest.main()
