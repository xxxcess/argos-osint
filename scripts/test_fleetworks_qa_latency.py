"""Offline coverage for the packaged Assistant latency comparison."""

from copy import deepcopy
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest import mock

import fleetworks_qa_latency as latency


def synthetic_report():
    bench = latency.bench
    rows = [
        {"case": case, "question": question, "subject": subject, "iteration": 1,
         "route": "generated_reply", "state": "answered", "effective_model": "gpt2-small",
         "expected_route": "generated_reply", "admitted_to_worker": True,
         "checks_passed": True, "route_passed": True, "errors": [], "style_issues": [],
         "thinking_output_tokens": 20, "writing_output_tokens": 50,
         "first_answer_text_ms": 90, "terminal_ms": 150}
        for case, question, subject in bench.CASES
    ]
    # One outlier establishes that nearest-rank p95 uses the second slowest sample here.
    rows[-2].update(first_answer_text_ms=100.1, terminal_ms=200.1)
    rows[-1].update(first_answer_text_ms=2000, terminal_ms=3000)
    return {
        "target": "x86_64-unknown-linux-gnu", "host": {"system": "Linux", "release": "fixture", "arch": "x86_64"},
        "app_dirty": False, "app_revision": "a" * 40, "companion_sha256": "b" * 64,
        "pack_manifest_sha256": "c" * 64, "warmup_turns": 0,
        "inference_profile": bench.qa.checked_inference_profile({}),
        "writing_output_max_tokens": bench.qa.WRITING_OUTPUT_TOKENS,
        "initial_shutdown": "checkpointed", "restart_shutdown": "checkpointed",
        "paused_job_thread_survived_restart": True,
        "summary": {"p95_first_answer_text_ms": 1, "p95_generated_ms": 1},
        "cases": rows,
    }


class QaLatencyTests(unittest.TestCase):
    def setUp(self):
        self.baseline = synthetic_report()
        self.candidate = deepcopy(self.baseline)
        self.candidate.update(app_revision="d" * 40, companion_sha256="e" * 64, pack_manifest_sha256="f" * 64)

    def test_recomputes_p95_from_samples_and_accepts_exact_threshold(self):
        self.candidate["cases"][-2].update(first_answer_text_ms=110.11, terminal_ms=220.11)
        comparison = latency.compare_reports(self.baseline, self.candidate)
        self.assertTrue(comparison["passed"])
        self.assertEqual(comparison["cases_per_report"], len(self.baseline["cases"]))
        self.assertEqual(comparison["metrics"]["first_answer_text_ms"], {
            "baseline_p95": 100.1, "candidate_p95": 110.11, "passed": True,
        })
        self.assertEqual(comparison["metrics"]["terminal_ms"], {
            "baseline_p95": 200.1, "candidate_p95": 220.11, "passed": True,
        })

    def test_fails_if_only_one_latency_regresses(self):
        for metric, value in (("first_answer_text_ms", 110.12), ("terminal_ms", 220.12)):
            with self.subTest(metric=metric):
                candidate = deepcopy(self.candidate)
                candidate["cases"][-2][metric] = value
                comparison = latency.compare_reports(self.baseline, candidate)
                self.assertFalse(comparison["passed"])
                self.assertFalse(comparison["metrics"][metric]["passed"])

    def test_reads_fresh_benchmark_reports_and_their_resolved_budgets(self):
        bench = latency.bench
        target = self.baseline["target"]
        args = SimpleNamespace(app=Path("fixture"), inference_profile=None, iterations=1,
                               manifest_sha256=self.baseline["pack_manifest_sha256"], warmup_turns=0)
        manifest = {"target": target, "revision": self.baseline["app_revision"], "dirty": False}
        run_fields = ("initial_shutdown", "restart_shutdown", "paused_job_thread_survived_restart", "cases")
        run = {field: self.baseline[field] for field in run_fields}
        with (mock.patch.object(bench, "verify_companion", return_value=(None, manifest,
                                                                         self.baseline["companion_sha256"])),
              mock.patch.object(bench, "run_iteration", return_value=run)):
            report = bench.benchmark(args)
        self.assertEqual(report["summary"]["p95_generated_ms"], 200.1)
        self.assertEqual(report["summary"]["p95_first_answer_text_ms"], 100.1)
        self.assertEqual(report["inference_profile"], bench.qa.checked_inference_profile({}))
        self.assertEqual(report["writing_output_max_tokens"], bench.qa.WRITING_OUTPUT_TOKENS)
        self.assertTrue(latency.compare_reports(report, report)["passed"])

    def test_requires_matching_target_host_warmup_and_budgets(self):
        for field, value in (
            ("target", "x86_64-apple-darwin"), ("host", {**self.baseline["host"], "release": "other"}),
            ("warmup_turns", 1), ("writing_output_max_tokens", 100),
            ("inference_profile", latency.bench.qa.checked_inference_profile({"trace_max": 80})),
        ):
            with self.subTest(field=field):
                with self.assertRaisesRegex(ValueError, field):
                    latency.compare_reports(self.baseline, {**self.candidate, field: value})

    def test_failed_or_duplicated_cases_and_missing_samples_are_rejected(self):
        for fields, message in (
            ({"case": self.candidate["cases"][1]["case"]}, "unexpected workload"),
            ({"route": "direct_evidence"}, "successful generated answer"),
            ({"checks_passed": False}, "successful generated answer"),
            ({"writing_output_tokens": 130}, "output token count"),
            ({"first_answer_text_ms": None}, "invalid latency samples"),
            ({"terminal_ms": float("inf")}, "invalid latency samples"),
        ):
            with self.subTest(fields=fields):
                candidate = deepcopy(self.candidate)
                candidate["cases"][0].update(fields)
                with self.assertRaisesRegex(ValueError, message):
                    latency.compare_reports(self.baseline, candidate)

        self.candidate["cases"].pop()
        with self.assertRaisesRegex(ValueError, "complete benchmark iterations"):
            latency.compare_reports(self.baseline, self.candidate)

    def test_multi_iteration_reports_require_matching_completed_runs(self):
        def double(report):
            run_fields = ("initial_shutdown", "restart_shutdown", "paused_job_thread_survived_restart")
            run = {field: report.pop(field) for field in run_fields}
            report["iterations"] = [dict(run), dict(run)]
            report["cases"] += [dict(row, iteration=2) for row in report["cases"]]

        double(self.candidate)
        with self.assertRaisesRegex(ValueError, "measured iteration count"):
            latency.compare_reports(self.baseline, self.candidate)
        double(self.baseline)
        self.assertEqual(latency.compare_reports(self.baseline, self.candidate)["cases_per_report"],
                         2 * len(latency.bench.CASES))
        self.candidate["iterations"][1]["restart_shutdown"] = "timed_out"
        with self.assertRaisesRegex(ValueError, "completed benchmark runs"):
            latency.compare_reports(self.baseline, self.candidate)

    def test_cli_emits_reproducible_nonpassing_receipt(self):
        self.candidate["cases"][-2]["terminal_ms"] = 225
        with tempfile.TemporaryDirectory() as temporary:
            baseline_path = Path(temporary) / "baseline.json"
            baseline_path.write_text(json.dumps(self.baseline), encoding="utf-8")
            candidate_path = Path(temporary) / "candidate.json"
            candidate_path.write_text(json.dumps(self.candidate), encoding="utf-8")
            run = subprocess.run([sys.executable, "-B", latency.__file__, str(baseline_path), str(candidate_path)],
                                 check=False, capture_output=True, text=True)
            self.assertEqual(run.returncode, 1, run.stderr)
            comparison = json.loads(run.stdout)
            self.assertFalse(comparison["passed"])
            self.assertEqual(comparison["candidate"]["report_sha256"],
                             hashlib.sha256(candidate_path.read_bytes()).hexdigest())


if __name__ == "__main__":
    unittest.main()
