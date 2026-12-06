"""Offline checks for dispatching canonical verification jobs to Depot CI."""

import ast
import json
import re
import subprocess
import sys
import tempfile
import unittest
import urllib.request
from email.message import Message
from io import BytesIO, StringIO
from pathlib import Path
from textwrap import dedent
from unittest.mock import patch
from urllib.response import addinfourl

from inbox_qa_artifact import find_artifact

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import depot_native_ci
import depot_review_ci

BROKER = Path(__file__).resolve().parents[1] / "workflows" / "fleetworks-depot-review.yml"
HEAD = "a" * 40
RUN = "1234"
REF = "refs/heads/candidate"


def broker_step(name):
    return BROKER.read_text().split(f"      - name: {name}\n", 1)[1].split("\n      - name: ", 1)[0]


def broker_python(name):
    return dedent(broker_step(name).split("python3 -I - <<'PY'\n", 1)[1].rsplit("\n          PY", 1)[0])


class DepotReviewTests(unittest.TestCase):
    def render(self, lane, arch, **options):
        return depot_review_ci.render(lane, arch, HEAD, RUN, REF, **options)

    def bind(self, workflow, **identity):
        script = broker_python("Bind the verified definition to this Actions attempt")
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            artifact = directory / "depot-review-definition"
            artifact.mkdir()
            (artifact / "depot-review.yml").write_text(workflow)
            env = {"RUNNER_TEMP": temporary, "LANE": "native", "ARCH": "amd64", "EXPECTED_HEAD": HEAD,
                   "SOURCE_REF": REF, "GITHUB_RUN_ID": RUN, "GITHUB_RUN_ATTEMPT": "2", **identity}
            result = subprocess.run([sys.executable, "-I", "-"], input=script, text=True,
                                    capture_output=True, env=env, timeout=5)
            bound = directory / "depot-review.yml"
            return result, bound.read_text() if bound.exists() else ""

    def test_review_renders_one_exact_job_and_a_supported_sandbox(self):
        expected = (
            ("native", "amd64", "native_linux", "x86_64", "Package and verify"),
            ("pack", "amd64", "linux", "x86_64", "Link, test, archive and verify"),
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

    def test_depot_core_passes_one_architecture_per_selected_job(self):
        core = (depot_review_ci.WORKFLOWS / "gsd-nightly-core.yml").read_text()
        jobs = dict(re.findall(
            r"(?ms)^  (embedded_depot|server_depot|bert_depot):\n(.*?)(?=^  \w+:|\Z)", core
        ))
        self.assertEqual(set(jobs), {"embedded_depot", "server_depot", "bert_depot"})
        for lane, job in jobs.items():
            with self.subTest(lane=lane):
                self.assertIn("fail-fast: false", job)
                self.assertIn("include: ${{ fromJson(inputs.backend-matrix) }}", job)
                self.assertIn("arch: ${{ matrix.arch }}", job)
                self.assertNotIn("inputs.backend-arch", job)

    def test_native_release_uses_the_release_profile_and_version(self):
        debug = self.render("native", "amd64")
        self.assertIn("LINUX_PROFILE: ${{ fromJSON('\"debug\"') }}", debug)
        self.assertIn("key: depot-review-", debug)
        for version in ("0.63.0-nightly.1.g" + HEAD, "0.63.0+dev.g" + HEAD):
            with self.subTest(version=version):
                release = self.render("native", "amd64", release_version=version)
                self.assertIn("LINUX_PROFILE: ${{ fromJSON('\"release\"') }}", release)
                self.assertIn(f"RELEASE_VERSION: ${{{{ {depot_review_ci.expression(version)} }}}}", release)
                self.assertIn("key: depot-release-", release)
                self.assertNotIn("key: depot-review-", release)
        with self.assertRaisesRegex(ValueError, "release version"):
            self.render("native", "amd64", release_version="1.0.0'${{ github.token }}")

    def test_pack_selects_the_exact_linux_target_and_requested_checks(self):
        disabled = self.render("pack", "amd64")
        self.assertIn("QA_TARGET: ${{ fromJSON('\"x86_64-unknown-linux-gnu\"') }}", disabled)
        self.assertIn("if: fromJSON('false')", disabled)
        enabled = self.render("pack", "arm64", inbox_qa=True, probe_all_models=True)
        self.assertIn("QA_TARGET: ${{ fromJSON('\"aarch64-unknown-linux-gnu\"') }}", enabled)
        self.assertIn("container: python:3.11-bookworm", enabled)
        self.assertIn("if: always() && fromJSON('true')", enabled)
        self.assertIn("timeout-minutes: ${{ fromJSON('true') && 85 || 60 }}", enabled)
        self.assertNotIn("    if: endsWith(", enabled)

    def test_definition_download_uses_the_successful_producer_id_in_the_same_run(self):
        workflow = BROKER.read_text()
        self.assertIn("definition-id: ${{ steps.definition.outputs.artifact-id }}", workflow)
        download = broker_step("Download the reviewed job definition")
        self.assertIn("artifact-ids: ${{ needs.prepare.outputs.definition-id }}", download)
        self.assertIn("repository: ${{ github.repository }}", download)
        self.assertIn("run-id: ${{ github.run_id }}", download)
        self.assertIn("github-token: ${{ github.token }}", download)
        self.assertIn("digest-mismatch: error", download)
        self.assertNotIn("github.run_attempt", download)

    def test_same_native_definition_can_package_on_the_original_and_retried_attempts(self):
        definition = self.render("native", "amd64", capture_ui=True)
        for attempt in ("1", "2"):
            with self.subTest(attempt=attempt):
                result, bound = self.bind(definition, GITHUB_RUN_ATTEMPT=attempt)
                self.assertEqual(result.returncode, 0, result.stderr)
                run_expression = f"${{{{ {depot_review_ci.expression(RUN)} }}}}"
                attempt_expression = f"${{{{ {depot_review_ci.expression(attempt)} }}}}"
                self.assertIn(f'--run-id "{run_expression}" --run-attempt "{attempt_expression}"', bound)
                names = [line for line in bound.splitlines() if "name: Fleetworks-Linux-Desktop-" in line]
                self.assertEqual(len(names), 3)
                self.assertTrue(all(f"{run_expression}.{attempt_expression}" in name for name in names))
                self.assertNotIn("github.run_id", bound)
                self.assertNotIn("github.run_attempt", bound)
                pack_attempt = depot_review_ci.expression(attempt)
                self.assertIn(f"PACK_RUN_ATTEMPT: ${{{{ {pack_attempt} || {pack_attempt} }}}}", bound)

    def test_pack_receipt_and_artifact_names_share_the_callers_actions_identity(self):
        definition = self.render("pack", "amd64", inbox_qa=True, probe_all_models=True)
        for attempt in ("1", "2"):
            with self.subTest(attempt=attempt):
                result, bound = self.bind(definition, LANE="pack", GITHUB_RUN_ATTEMPT=attempt)
                self.assertEqual(result.returncode, 0, result.stderr)
                run_expression = f"${{{{ {depot_review_ci.expression(RUN)} }}}}"
                attempt_expression = f"${{{{ {depot_review_ci.expression(attempt)} }}}}"
                self.assertIn(f"FLEETWORKS_ACTIONS_RUN_ID: {run_expression}", bound)
                self.assertIn(f"FLEETWORKS_ACTIONS_RUN_ATTEMPT: {attempt_expression}", bound)
                self.assertIn('run_id=os.environ["FLEETWORKS_ACTIONS_RUN_ID"]', bound)
                self.assertIn('run_attempt=int(os.environ["FLEETWORKS_ACTIONS_RUN_ATTEMPT"])', bound)
                names = [line for line in bound.splitlines() if "name: Fleetworks-Inbox-QA-" in line]
                self.assertEqual(len(names), 3)
                self.assertTrue(all(f"{run_expression}.{attempt_expression}" in name for name in names))
                self.assertNotIn("github.run_id", bound)
                self.assertNotIn("github.run_attempt", bound)

    def test_retried_native_review_can_reuse_the_exact_pack_and_stream_gate(self):
        pack = "Fleetworks-Inbox-QA-Pack-x86_64-unknown-linux-gnu"
        gate = "Fleetworks-Inbox-QA-Stream-Gate-x86_64-unknown-linux-gnu"
        names = [f"{pack}-{HEAD}-{RUN}.1", f"{gate}-{HEAD}-{RUN}.1", f"{gate}-{HEAD}-{RUN}.2",
                 f"{pack}-{'b' * 40}-{RUN}.2", f"{pack}-{HEAD}-{int(RUN) + 1}.2", f"{pack}-{HEAD}-{RUN}.3"]
        artifacts = [{"id": index, "name": name, "expired": False} for index, name in enumerate(names, 1)]
        pack_id, pack_attempt = find_artifact(artifacts, pack, HEAD, RUN, 2)
        self.assertEqual((pack_id, pack_attempt), (1, 1))
        self.assertEqual(find_artifact(artifacts, gate, HEAD, RUN, 2, pack_attempt), (2, 1))

    def test_broker_keeps_the_exact_source_ref_when_binding_attempt_expressions(self):
        source_ref = "refs/heads/github.run_attempt"
        definition = depot_review_ci.render("native", "amd64", HEAD, RUN, source_ref)
        result, bound = self.bind(definition, SOURCE_REF=source_ref)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(bound.count("github.run_attempt"), 1)
        self.assertIn(f"# GitHub Actions {RUN} {HEAD} {source_ref}\n", bound)

    def test_broker_rejects_definition_from_a_different_actions_identity(self):
        definition = self.render("native", "amd64")
        for name, value in (("GITHUB_RUN_ID", "9999"), ("GITHUB_RUN_ATTEMPT", "0"),
                            ("EXPECTED_HEAD", "b" * 40), ("SOURCE_REF", "refs/heads/other"),
                            ("LANE", "web"), ("ARCH", "arm64")):
            with self.subTest(name=name, value=value):
                result, bound = self.bind(definition, **{name: value})
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("differs from its Actions identity", result.stderr)
                self.assertEqual(bound, "")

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
            depot_review_ci.render("web", "amd64", "0" * 40, RUN, REF)
        with self.assertRaisesRegex(ValueError, "Actions run ID"):
            depot_review_ci.render("web", "amd64", HEAD, "not-a-run", REF)
        with self.assertRaisesRegex(ValueError, "source branch ref"):
            depot_review_ci.render("web", "amd64", HEAD, RUN, "refs/tags/v1")
        with self.assertRaisesRegex(ValueError, "AMD64"):
            self.render("web", "arm64")


class DepotReviewAuthenticationTests(unittest.TestCase):
    def review_opener(self, transport=None):
        script = broker_python("Dispatch the candidate and collect exact-revision evidence")
        opener = next(node for node in ast.parse(script).body
                      if isinstance(node, ast.FunctionDef) and node.name == "review_opener")
        build_opener = urllib.request.build_opener
        namespace = {"re": re, "BaseHandler": urllib.request.BaseHandler,
                     "build_opener": build_opener if transport is None
                     else lambda handler: build_opener(handler, transport)}
        exec(compile(ast.Module(body=[opener], type_ignores=[]), str(BROKER), "exec"), namespace)
        return namespace["review_opener"]

    def test_broker_accepts_the_exact_commit_ref_reported_by_depot_api_runs(self):
        script = broker_python("Dispatch the candidate and collect exact-revision evidence")
        validator = next(node for node in ast.parse(script).body
                         if isinstance(node, ast.FunctionDef) and node.name == "matches_review_run")
        namespace = {}
        exec(compile(ast.Module(body=[validator], type_ignores=[]), str(BROKER), "exec"), namespace)
        matches_review_run = namespace["matches_review_run"]
        repository = "owner/repo"
        run = {"status": "finished", "runId": "depot-run", "orgId": "review-org",
               "repo": repository, "sha": HEAD, "ref": HEAD, "trigger": "api"}
        expected = ("depot-run", repository, HEAD, REF, "review-org")
        self.assertTrue(matches_review_run(run, *expected))
        self.assertTrue(matches_review_run(dict(run, ref=REF), *expected))
        for field, value in (("status", "failed"), ("runId", "other-run"), ("orgId", "other-org"),
                             ("repo", "owner/other"), ("sha", "b" * 40), ("ref", "refs/heads/other"),
                             ("trigger", "push")):
            with self.subTest(field=field):
                self.assertFalse(matches_review_run(dict(run, **{field: value}), *expected))

    def test_org_binding_uses_only_a_validated_repository_setting(self):
        opener = self.review_opener()
        self.assertIn("DEPOT_REVIEW_CI_ORG_ID: ${{ vars.DEPOT_REVIEW_CI_ORG_ID }}", BROKER.read_text())
        for value in ("", " org", "https://depot.dev/orgs/review", "org\r\nInjected: value"):
            with self.subTest(value=value), self.assertRaisesRegex(SystemExit, "DEPOT_REVIEW_CI_ORG_ID"):
                opener(depot_native_ci.API, value)

    def test_trusted_api_calls_send_the_org_and_storage_downloads_do_not(self):
        organization = "review-org"
        storage_url = "https://signed-storage.example/download"
        requests = []

        class OfflineTransport(urllib.request.HTTPSHandler):
            def https_open(self, request):
                requests.append(request)
                method = request.full_url.rsplit("/", 1)[-1]
                payload = b"test" if request.full_url == storage_url else json.dumps(
                    {"url": storage_url} if method == "GetArtifactDownloadURL" else {},
                ).encode()
                response = addinfourl(BytesIO(payload), Message(), request.full_url, code=200)
                response.msg = "OK"
                return response

        opener = self.review_opener(OfflineTransport())(depot_native_ci.API, organization)
        methods = ("Run", "GetRun", "GetRunStatus", "GetJob", "ListArtifacts", "CancelRun")
        with patch.object(urllib.request, "_opener", opener), tempfile.TemporaryDirectory() as temporary:
            for method in methods:
                depot_native_ci.depot_request(method, "synthetic-token")
            destination = Path(temporary) / "artifact.zip"
            depot_native_ci.download_artifact("synthetic-token", {"artifactId": "artifact", "sizeBytes": 4},
                                              destination)
            self.assertEqual(destination.read_bytes(), b"test")

        self.assertEqual([request.full_url.rsplit("/", 1)[-1] for request in requests[:-1]],
                         [*methods, "GetArtifactDownloadURL"])
        for request in requests[:-1]:
            headers = {key.lower(): value for key, value in request.header_items()}
            self.assertEqual(headers["x-depot-org"], organization)
            self.assertEqual(headers["authorization"], "Bearer synthetic-token")
            redirected = urllib.request.HTTPRedirectHandler().redirect_request(
                request, None, 302, "Found", Message(), storage_url,
            )
            self.assertNotIn("authorization", {key.lower() for key, _ in redirected.header_items()})
            self.assertNotIn("x-depot-org", {key.lower() for key, _ in redirected.header_items()})
        self.assertEqual(requests[-1].full_url, storage_url)
        self.assertNotIn("authorization", {key.lower() for key, _ in requests[-1].header_items()})
        self.assertNotIn("x-depot-org", {key.lower() for key, _ in requests[-1].header_items()})


CARGO_LOG = [
    "   Compiling argos-osint-api v0.5.1",
    "running 3 tests",
    "test seed::resumes ... ok",
    "\x1b[31mtest seed::admits_resumed_actor ... FAILED\x1b[0m",
    "failures:",
    "thread 'seed::admits_resumed_actor' panicked at crates/api/tests/seed.rs:42:9:",
    "::set-output name=owned::yes",
    "token=synthetic-token Authorization: Bearer abc123",
    "test result: FAILED. 1 passed; 1 failed; 0 ignored",
]


class DepotFailureLogTests(unittest.TestCase):
    def pages(self, attempt_lines):
        """Serve attempt logs two lines per page, as GetJobAttemptLogs does."""
        calls = []

        def request(method, token, **fields):
            calls.append((method, fields))
            if method == "GetRunStatus":
                return {"workflows": [{"jobs": [
                    {"jobId": "ok", "jobKey": "setup", "attempts": [{"attemptId": "a0", "attempt": 1, "status": "finished"}]},
                    {"jobId": "j", "jobKey": "test", "jobDisplayName": "Native tests", "attempts": [
                        {"attemptId": "old", "attempt": 1, "status": "failed"},
                        {"attemptId": "a1", "attempt": 2, "status": "failed"}]},
                ]}]}
            start = int(fields["pageToken"] or 0)
            end = start + 2
            return {"lines": [{"body": line} for line in attempt_lines[start:end]],
                    "nextPageToken": str(end) if end < len(attempt_lines) else ""}

        return request, calls

    def test_excerpt_keeps_test_failure_lines_and_a_bounded_tail(self):
        lines = [f"line {number}" for number in range(1000)]
        lines[10] = "test early::case ... FAILED"
        lines[500] = "thread 'x' panicked at src/lib.rs:1:1:"
        found, end = depot_native_ci.failure_excerpt(lines, tail=400)
        self.assertEqual(found, [lines[10], lines[500]])
        self.assertEqual(end, lines[-400:])

    def test_clean_line_drops_color_control_bytes_and_credentials(self):
        cleaned = depot_native_ci.clean_log_line(CARGO_LOG[3] + "\x00", "synthetic-token")
        self.assertEqual(cleaned, "test seed::admits_resumed_actor ... FAILED")
        cleaned = depot_native_ci.clean_log_line(CARGO_LOG[7], "synthetic-token")
        self.assertNotIn("synthetic-token", cleaned)
        self.assertNotIn("abc123", cleaned)
        self.assertEqual(len(depot_native_ci.clean_log_line("x" * 5000, "")), depot_native_ci.LOG_LINE_CHARS)

    def test_report_prints_the_failing_attempts_log_and_saves_it(self):
        request, calls = self.pages(CARGO_LOG)
        with tempfile.TemporaryDirectory() as temporary, patch.object(depot_native_ci, "depot_request", request):
            summary = Path(temporary) / "summary.md"
            with patch("sys.stdout", new_callable=StringIO) as printed:
                depot_native_ci.report_failure("synthetic-token", "run", temporary, summary)
            saved = (Path(temporary) / "depot-failure.log").read_text()
            written = summary.read_text()
        output = printed.getvalue()
        self.assertEqual({fields["attemptId"] for method, fields in calls if method == "GetJobAttemptLogs"}, {"a1"})
        self.assertEqual(len([1 for method, _ in calls if method == "GetJobAttemptLogs"]), 5)
        for text in (output, saved, written):
            self.assertIn("Native tests (attempt 2, failed)", text)
            self.assertIn("test seed::admits_resumed_actor ... FAILED", text)
            self.assertIn("panicked at crates/api/tests/seed.rs:42:9", text)
            self.assertIn("test result: FAILED. 1 passed; 1 failed", text)
            self.assertNotIn("synthetic-token", text)
            self.assertNotIn("abc123", text)
        self.assertIn("::group::Depot failure log", output)
        self.assertIn("### Depot failure log", written)
        # The log's own workflow command is printed between stop-commands markers.
        stop = re.search(r"^::stop-commands::(\w+)$", output, re.M).group(1)
        self.assertLess(output.index(f"::stop-commands::{stop}"), output.index("::set-output"))
        self.assertGreater(output.index(f"::{stop}::"), output.index("::set-output"))

    def test_report_falls_back_to_a_warning_when_logs_are_unavailable(self):
        def denied(method, token, **fields):
            raise RuntimeError(f"Depot {method} returned HTTP 403")

        with tempfile.TemporaryDirectory() as temporary, patch.object(depot_native_ci, "depot_request", denied):
            with patch("sys.stdout", new_callable=StringIO) as printed:
                depot_native_ci.report_failure("synthetic-token", "run", temporary)
            self.assertFalse((Path(temporary) / "depot-failure.log").exists())
        self.assertEqual(printed.getvalue().strip(),
                         "::warning::Unable to fetch Depot failure logs: Depot GetRunStatus returned HTTP 403")

    def test_broker_prints_the_log_before_each_failure_and_keeps_it_as_an_artifact(self):
        script = broker_python("Dispatch the candidate and collect exact-revision evidence")
        self.assertEqual(script.count("fail(f\""), 3)
        self.assertEqual(script.count("raise SystemExit(f\"Depot "), 0)
        self.assertIn('report_failure(token, run_id, directory, os.environ["GITHUB_STEP_SUMMARY"])\n    raise SystemExit(message)', script)
        step = broker_step("Retain the Depot failure log")
        self.assertIn("if: failure()", step)
        self.assertIn("depot-failure.log", step)
