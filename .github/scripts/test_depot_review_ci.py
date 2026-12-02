"""Offline checks for dispatching canonical verification jobs to Depot CI."""

import re
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import depot_review_ci


class DepotReviewTests(unittest.TestCase):
    def render(self, lane, arch, **options):
        return depot_review_ci.render(lane, arch, "a" * 40, "1234", "2", **options)

    def test_review_renders_one_exact_job_and_a_supported_sandbox(self):
        expected = (
            ("native", "amd64", "native_linux", "x86_64", "Package and verify"),
            ("embedded", "arm64", "embedded", "aarch64", "Restrict SQLite"),
            ("server", "arm64", "server", "aarch64", "Exercise bootstrap"),
            ("bert", "arm64", "runtime", "aarch64", "extracted bundle"),
            ("web", "amd64", "web", "x86_64", "Run offline browser contracts"),
        )
        for lane, arch, job, machine, step in expected:
            with self.subTest(lane=lane, arch=arch):
                source = self.render(lane, arch)
                self.assertEqual(re.findall(r"(?m)^  ([a-z_]+):$", source), [job])
                self.assertIn(f"runs-on: {depot_review_ci.ARCHITECTURES[arch][0]}", source)
                self.assertIn(f'test "$(uname -m)" = "{machine}"', source)
                self.assertIn("contents: read", source)
                self.assertIn("a" * 40, source)
                self.assertIn(step, source)
                references = source.replace("secrets.GITHUB_TOKEN", "") if lane == "native" else source
                self.assertNotRegex(references, r"\b(inputs|needs|secrets)\.")

    def test_backend_and_web_options_are_available_to_the_canonical_steps(self):
        server = self.render("server", "arm64", full=False, storage=True, queue=True)
        self.assertIn("if: fromJSON('true') && !fromJSON('false')", server)
        self.assertIn("if: fromJSON('true')", server)
        self.assertIn("aarch64-unknown-linux-gnu", server)
        self.assertIn("depot-review-distributed-backend", server)
        web = self.render("web", "amd64", development=True)
        self.assertIn("|| fromJSON('true')", web)
        self.assertIn("Fleetworks-Intel-Web-Playwright-Reports-and-Captures-", web)
        embedded = self.render("embedded", "arm64", scoped=False)
        self.assertIn("if: ${{ !fromJSON('false') }}", embedded)

    def test_first_pass_native_package_is_bound_to_the_github_attempt(self):
        native = self.render("native", "amd64", capture_ui=True)
        self.assertIn("--run-id", native)
        self.assertIn(depot_review_ci.expression("1234"), native)
        self.assertIn(depot_review_ci.expression("2"), native)
        self.assertNotIn("github.run_id", native)
        self.assertNotIn("github.run_attempt", native)

    def test_verified_native_pack_stays_on_the_originating_actions_run(self):
        filename, _ = depot_review_ci.LANES["native"]
        source = (depot_review_ci.WORKFLOWS / filename).read_text()
        head = "    runs-on: ubuntu-24.04\n"
        gate = (
            "    needs: inbox_qa_pack\n"
            "    if: ${{ !cancelled() && (needs.inbox_qa_pack.result == 'success' || "
            "needs.inbox_qa_pack.result == 'skipped') }}\n"
        )
        if gate not in source:
            source = source.replace(head, gate + head, 1)
            source += (
                "      - run: test -n \"${{ inputs.pack-run-id }}\"\n"
                "        env:\n"
                "          GH_TOKEN: ${{ secrets.GITHUB_TOKEN }}\n"
            )
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary)
            (path / filename).write_text(source)
            with patch.object(depot_review_ci, "WORKFLOWS", path):
                native = self.render("native", "amd64")
        self.assertIn("  actions: read\n", native)
        self.assertIn("secrets.GITHUB_TOKEN", native)
        self.assertNotIn("needs: inbox_qa_pack", native)
        self.assertIn(depot_review_ci.expression("1234"), native)

    def test_rejects_invalid_head_action_identity_and_native_architecture(self):
        with self.assertRaisesRegex(ValueError, "nonzero source SHA"):
            depot_review_ci.render("web", "amd64", "0" * 40, "1234", "2")
        with self.assertRaisesRegex(ValueError, "Actions run and attempt"):
            depot_review_ci.render("web", "amd64", "a" * 40, "1234", "not-an-attempt")
        with self.assertRaisesRegex(ValueError, "AMD64"):
            self.render("web", "arm64")
