"""Offline regression coverage for the packaged workstation benchmark."""

import io
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest import mock

import fleetworks_workstation_bench as bench


class WorkstationBenchTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.app = self.root / "Fleetworks"
        self.binary = self.app / "bin/argos-api-host"
        self.binary.parent.mkdir(parents=True)
        self.binary.write_bytes(b"fixture companion")
        self.binary.chmod(0o700)
        self.manifest = self.app / "share/fleetworks/fleetworks-manifest.json"
        self.manifest.parent.mkdir(parents=True)
        self.digest = bench.pack.sha256(self.binary)
        self.data = {"target": "x86_64-unknown-linux-gnu", "revision": "a" * 40, "dirty": False,
                     "files": {"bin/argos-api-host": self.digest}}
        self.manifest.write_text(json.dumps(self.data), encoding="utf-8")
        for attribute, value in (("system", "Linux"), ("machine", "x86_64")):
            patch = mock.patch.object(bench.platform, attribute, return_value=value)
            patch.start()
            self.addCleanup(patch.stop)

    def test_companion_digest_is_checked_before_launch(self):
        binary, _, digest = bench.verify_companion(self.app)
        self.assertEqual(binary, self.binary)
        self.assertEqual(digest, self.digest)
        self.binary.write_bytes(b"changed companion")
        args = SimpleNamespace(app=self.app)
        with mock.patch.object(bench, "run_iteration") as run:
            with self.assertRaisesRegex(ValueError, "Companion SHA-256"):
                bench.benchmark(args)
            run.assert_not_called()

    def test_manifest_must_match_host_and_be_bounded_and_unlinked(self):
        for target in ("aarch64-apple-darwin", "aarch64-unknown-linux-gnu"):
            self.manifest.write_text(json.dumps({**self.data, "target": target}), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "does not match the benchmark host"):
                bench.verify_companion(self.app)
        self.manifest.write_bytes(b" " * (bench.MAX_APP_MANIFEST_BYTES + 1))
        with self.assertRaisesRegex(ValueError, "bounded regular file"):
            bench.verify_companion(self.app)
        outside = self.root / "linked.json"
        outside.write_text(json.dumps(self.data), encoding="utf-8")
        self.manifest.unlink()
        self.manifest.symlink_to(outside)
        with self.assertRaisesRegex(ValueError, "unlinked paths"):
            bench.verify_companion(self.app)

    def test_operational_replies_must_copy_entire_passages(self):
        def finding(key, text):
            return {"source": {"kind": "readiness", "id": key}, "text": text,
                    "observed_at": "2026-11-25T18:00:00Z", "start": 0, "end": len(text),
                    "provenance": {"kind": "current"}}

        catalog = "Actor catalog is not ready. No completed seed was verified."
        gateway = "Gateway is ready."
        turn = {"state": "answered", "findings": [finding("actor_catalog", catalog), finding("gateway", gateway)],
                "reply": f"Here are the current checks. {catalog} {gateway}"}
        oracle = {"checks": {"actor_catalog": "not_ready", "gateway": "ready"}}
        self.assertEqual(bench.factual_errors(turn, "overview", oracle, None), [])
        turn["reply"] = "Gateway is ready. No completed seed was verified."
        self.assertIn("published reply differs from its complete cited passages",
                      bench.factual_errors(turn, "overview", oracle, None))
        turn["findings"] = [finding("actor_catalog", catalog)]
        turn["reply"] = catalog
        self.assertIn("mixed overview must cite both the ready Gateway and the Actor catalog blocker",
                      bench.factual_errors(turn, "overview", oracle, None))
        self.assertEqual(bench.factual_errors(turn, "blockers", oracle, None), [])
        turn["reply"] = f"{catalog} {bench.CATALOG_GUIDANCE}"
        self.assertEqual(bench.factual_errors(turn, "catalog", oracle, None), [])

    def test_marker_spacing_and_decimal_sentence_boundaries(self):
        for text in ("Earlier  user", "Earlier\tassistant", "Current\nuser"):
            self.assertTrue(bench.contains_prompt_marker(text), text)
        self.assertEqual(bench.sentences("CPU is 25.5%. What now? Hello!"),
                         ["cpu is 25.5%", "what now", "hello"])

    def test_follow_up_and_explicit_comparison_require_different_evidence(self):
        def reading(value, minute, provenance):
            text = f"The API host memory usage is {value // 10}.{value % 10}%."
            return {"source": {"kind": "host_metric", "id": "memory"}, "text": text,
                    "measurement": {"unit": "percent_tenths", "value": value},
                    "observed_at": f"2026-11-25T18:{minute}:00Z", "start": 0, "end": len(text),
                    "provenance": {"kind": provenance}}

        current = reading(480, "01", "current")
        prior = reading(470, "00", "previous_observation")
        turn = {"state": "answered", "findings": [current], "used_previous_exchange": True}
        self.assertEqual(bench.factual_errors(turn, "follow_up", {}, prior), [])
        self.assertTrue(bench.factual_errors(turn, "comparison", {}, prior))
        turn["findings"].append(prior)
        self.assertTrue(bench.factual_errors(turn, "follow_up", {}, prior))
        self.assertEqual(bench.factual_errors(turn, "comparison", {}, prior), [])

    def test_explicit_general_matches_each_pressure_band_to_its_cited_measurement(self):
        findings = []
        for key, label, value, band in (
            ("cpu", "API host CPU usage", 354, "normal"),
            ("memory", "API host memory usage", 897, "elevated"),
            ("disk", "API host storage volume usage", 953, "critical"),
        ):
            text = f"The {label} is {value / 10:.1f}% ({band} pressure)."
            findings.append({
                "source": {"kind": "host_metric", "id": key},
                "text": text, "label": label, "start": 0, "end": len(text),
                "observed_at": "2026-11-25T18:00:00Z",
                "measurement": {"unit": "percent_tenths", "value": value, "subject": label},
            })

        turn = {"state": "answered", "findings": findings, "thread": {"kind": "general"}}
        self.assertEqual(bench.factual_errors(turn, "resources", {}, None), [])
        wrong_pressure = findings[2]["text"].replace("critical", "elevated")
        findings[2] = {**findings[2], "text": wrong_pressure, "end": len(wrong_pressure)}
        self.assertIn("resource percentage or source disagrees with the frozen measurement",
                      bench.factual_errors(turn, "resources", {}, None))

    def test_reattached_job_progress_rejects_prior_job_evidence(self):
        text = "Actor catalog seed job is paused. Recorded progress is 1 of 3 actor rows processed (33%)."
        current = {"source": {"kind": "job", "id": "second-seed"}, "text": text,
                   "observed_at": "2026-11-25T18:01:00Z", "start": 0, "end": len(text),
                   "provenance": {"kind": "current"}}
        prior = {**current, "source": {"kind": "job", "id": "first-seed"},
                 "observed_at": "2026-11-25T18:00:00Z"}
        oracle = {"job": {"id": "second-seed", "state": "paused", "progress_done": 1, "progress_total": 3}}
        turn = {"state": "answered", "findings": [current], "reply": text}
        self.assertEqual(bench.factual_errors(turn, "job_progress", oracle, prior), [])
        turn["findings"].append(prior)
        error = "progress did not cite the selected job's current status, counts, and percentage"
        self.assertIn(error, bench.factual_errors(turn, "job_progress", oracle, prior))

        wrong_percent = text.replace("33%", "34%")
        turn = {"state": "answered", "findings": [{**current, "text": wrong_percent}], "reply": wrong_percent}
        self.assertIn(error, bench.factual_errors(turn, "job_progress", oracle, None))

    def test_sequential_busy_is_reported_as_a_failed_case(self):
        case = ("busy-1", "How far along is it?", "job_progress")
        source = {"kind": "job", "id": "seed-job"}
        request = mock.Mock(return_value=None)
        turn, timings, admitted = bench.read_turn(request, {}, *case[:2], source=source, job_notification=True)
        row = bench.result_row(case, turn, timings, admitted, {}, None)
        self.assertEqual(row["route"], "admission_busy")
        self.assertFalse(row["checks_passed"])
        self.assertFalse(row["admitted_to_worker"])
        request.assert_called_once_with("turns", {
            "request_id": "workstation-bench-busy-1", "context": {}, "question": case[1],
            "source": source, "job_notification": True,
        }, expected=(200, 201, 202, 429))

    def test_attached_greeting_rejects_job_details_and_previous_exchange(self):
        case = next(case for case in bench.CASES if case[0] == "paused-job-greeting")
        greeting = {"state": "answered", "notice": "greeting", "reply": "Hello!", "findings": [],
                    "context": {"model_windows": 1}, "thinking_trace": {"text": "Greet the operator briefly."}}
        self.assertTrue(bench.result_row(case, greeting, {}, True, {}, None)["checks_passed"])
        for change, error in (
            ({"reply": "Hello! Your seed job paused."}, "standalone greeting included job or workstation details"),
            ({"used_previous_exchange": True}, "standalone greeting reused a previous exchange"),
        ):
            with self.subTest(change=change):
                row = bench.result_row(case, {**greeting, **change}, {}, True, {}, None)
                self.assertFalse(row["checks_passed"])
                self.assertIn(error, row["errors"])

    def test_invalid_profile_fails_before_starting_an_iteration(self):
        profile = self.root / "profile.json"
        profile.write_text(json.dumps({"writing_input_max": 400, "writing_input_target": 512}),
                           encoding="utf-8")
        with mock.patch.object(bench, "run_iteration") as run:
            with self.assertRaisesRegex(ValueError, "Invalid GPT-2 writing input budget"):
                bench.benchmark(SimpleNamespace(app=self.app, inference_profile=profile))
            run.assert_not_called()

    def test_shutdown_timeout_keeps_the_report_and_fails_the_run(self):
        args = ["bench", "--app", str(self.app), "--pack-dir", str(self.root),
                "--manifest-sha256", self.digest]
        for evidence, diagnostic in (
            ({"paused_job_thread_survived_restart": False, "initial_shutdown": "timed_out",
              "restart_shutdown": "not_attempted"}, "first companion shutdown timed out before restart"),
            ({"paused_job_thread_survived_restart": True, "initial_shutdown": "checkpointed",
              "restart_shutdown": "timed_out"}, "restarted companion shutdown timed out"),
        ):
            with (self.subTest(diagnostic=diagnostic),
                  mock.patch.object(bench, "benchmark", return_value=evidence),
                  mock.patch.object(bench.sys, "argv", args),
                  mock.patch.object(bench.sys, "stdout", io.StringIO()) as stdout,
                  mock.patch.object(bench.sys, "stderr", io.StringIO()) as stderr):
                with self.assertRaises(SystemExit) as result:
                    bench.main()
                self.assertEqual(result.exception.code, 1)
                self.assertEqual(json.loads(stdout.getvalue()), evidence)
                self.assertIn(diagnostic, stderr.getvalue())


if __name__ == "__main__":
    unittest.main()
