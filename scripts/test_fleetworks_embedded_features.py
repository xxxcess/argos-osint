"""Regression checks for embedded matrix feature reuse."""
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import test_surreal as runner


class EmbeddedFeatures(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        patch = mock.patch.object(runner, "ROOT", self.root)
        patch.start()
        self.addCleanup(patch.stop)
        for path in runner.MARKER_CRATES.values():
            (self.root / path).mkdir(parents=True)
            (self.root / path / "Cargo.toml").touch()
        self.host = f"0argos-api-host v1 ({self.root}/services/api-host)|"
        self.default = self.host + "default,embedded (*)\n\n1other v1|default"
        self.explicit = self.default.replace("default,embedded", "embedded")

    def probe(self, other):
        with mock.patch.object(subprocess, "run", side_effect=[
            mock.Mock(stdout=self.default), mock.Mock(stdout=other)
        ]):
            return runner.reusable_embedded_flags()

    def test_only_known_marker_is_ignored(self):
        self.assertEqual(self.probe(self.explicit), runner.EMBEDDED_FLAGS)
        for change in ("extra", "default-extra", ""):
            self.assertEqual(self.probe(self.explicit.replace("|default", "|" + change)), [])
        self.assertEqual(self.probe(self.explicit.replace("embedded", "server")), [])

    def test_default_marker_is_observable(self):
        for code in ('#[cfg(feature = "default")]', 'env!("CARGO_FEATURE_DEFAULT")'):
            (self.root / "services/api-host/build.rs").write_text(code)
            self.assertEqual(self.probe(self.explicit), [])

    def test_inconclusive_probe_uses_defaults(self):
        self.assertEqual(self.probe("bad output"), [])
        with mock.patch.object(subprocess, "run", side_effect=OSError("no cargo")):
            self.assertEqual(runner.reusable_embedded_flags(), [])

    def test_both_commands_require_real_storage_and_all_targets(self):
        commands = []
        for args in ([], ["--reuse-embedded-features"]):
            with mock.patch.object(sys, "argv", ["test_surreal", "--mode", "embedded",
                                                "--no-fail-fast", *args]), \
                    mock.patch.object(runner, "reusable_embedded_flags", return_value=runner.EMBEDDED_FLAGS), \
                    mock.patch.object(subprocess, "run", return_value=mock.Mock(returncode=0)) as run:
                runner.main()
                env = run.call_args.kwargs["env"]
                self.assertEqual(env["ARGOS_SURREAL_MODE"], "embedded")
                self.assertEqual(env["ARGOS_SURREAL_REQUIRED"], "1")
                commands.append(run.call_args.args[0])
        baseline, optimized = commands
        self.assertIn("storage_memory", baseline)
        self.assertIn("--lib", baseline)
        self.assertIn("--bins", baseline)
        index = baseline.index("--lib")
        self.assertEqual(optimized, baseline[:index] + runner.EMBEDDED_FLAGS + baseline[index:])
