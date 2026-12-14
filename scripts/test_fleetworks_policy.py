"""Exercise staged Dataset Studio activation in isolated Embedded state."""

import contextlib
import hashlib
import io
import json
from pathlib import Path
import tempfile
import unittest

import fleetworks_policy as policy


class PolicyTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.store = self.root / "models/sampled"
        self.registry = self.store / "registry.json"
        self.source = self.root / "candidate.json"
        self.validator = self.root / "trainer"
        self.validator.write_text(
            "#!/bin/sh\n"
            'test "$1" = validate-sampled-policy && test "$2" = --input && '
            'test "$#" = 3 && grep -q "^qualified-" "$3"\n'
        )
        self.validator.chmod(0o700)

    def cli(self, *argv):
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(io.StringIO()):
            policy.main(["--state-root", str(self.root), *argv])
        return json.loads(out.getvalue())

    def install(self, data, digest=None):
        self.source.write_bytes(data)
        return self.cli("install", str(self.source), "--sha256",
                        digest or hashlib.sha256(data).hexdigest(), "--trainer", str(self.validator))

    def test_install_status_rollback_and_reset(self):
        self.assertEqual(self.cli("status"), policy.DEFAULT)
        self.assertFalse(self.store.exists())
        first = self.install(b"qualified-one")
        self.assertEqual(first["previous"], "bundled")
        archived = self.store / (first["active"] + ".json")
        self.assertEqual(archived.read_bytes(), b"qualified-one")
        self.assertEqual(archived.stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.registry.stat().st_mode & 0o777, 0o600)
        second = self.install(b"qualified-two")
        self.assertEqual(second["previous"], first["active"])
        self.assertEqual(self.install(b"qualified-two"), second)
        self.assertEqual(self.cli("status"), second)
        self.assertEqual(self.cli("rollback")["active"], first["active"])
        self.assertEqual(self.cli("rollback"), second)
        self.assertEqual(self.cli("bundled"), policy.DEFAULT)
        self.assertEqual(self.cli("status"), policy.DEFAULT)

    def test_bad_digest_size_or_rejected_candidate_leaves_selection_intact(self):
        first = self.install(b"qualified-one")
        for data, digest in [(b"qualified-two", "0" * 64), (b"bad", None),
                             (b"qualified-" + bytes(policy.MAX_BYTES), None)]:
            with self.assertRaises(SystemExit):
                self.install(data, digest)
            self.assertEqual(self.cli("status"), first)
        self.assertEqual(len(list(self.store.iterdir())), 2)

    def test_corruption_stops_rollback_and_bad_pointer_can_be_reset(self):
        first = self.install(b"qualified-one")
        second = self.install(b"qualified-two")
        (self.store / (first["active"] + ".json")).write_bytes(b"corrupt")
        with self.assertRaises(SystemExit):
            self.cli("rollback")
        self.assertEqual(self.cli("status"), second)
        self.registry.write_text(json.dumps(dict(second, active="../escape")))
        with self.assertRaises(SystemExit):
            self.cli("status")
        self.assertEqual(self.cli("bundled"), policy.DEFAULT)

    def test_reject_symlink_registry_paths_and_broad_state_permissions(self):
        self.root.chmod(0o755)
        with self.assertRaises(SystemExit):
            self.install(b"qualified-one")
        self.root.chmod(0o700)
        outside = self.root / "other"
        outside.mkdir()
        (self.root / "models").symlink_to(outside)
        with self.assertRaises(SystemExit):
            self.install(b"qualified-one")
        self.assertFalse(list(outside.iterdir()))


if __name__ == "__main__":
    unittest.main()
