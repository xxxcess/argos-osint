import unittest

import fleetworks_jobs_bench as bench


class JobsBenchTests(unittest.TestCase):
    def setUp(self):
        self.baseline = (
            "async fn exec() {}\n"
            "/// JOB-2: other test\n"
            "#[tokio::test]\n"
            f"async fn {bench.TEST_NAME}() {{\n"
            f"{bench.GUARD_RANK}"
            "}\n"
        )
        self.candidate = self.baseline.replace(bench.GUARD_RANK, bench.REPORT_BLOCK)

    def test_reporting_patch_requires_opt_in_and_preserves_contract(self):
        with self.assertRaisesRegex(ValueError, "instrumented replay"):
            bench.prepare_fixtures(self.baseline, self.candidate, instrument_missing=False)
        patched, provenance = bench.prepare_fixtures(
            self.baseline, self.candidate, instrument_missing=True,
        )
        self.assertEqual(patched, self.candidate)
        self.assertEqual(provenance, "instrumented_source_replay")
        self.assertEqual(
            bench.prepare_fixtures(self.candidate, self.candidate, instrument_missing=False),
            (self.candidate, "source_replay_with_committed_reporting"),
        )

    def test_timing_contract_rejects_changed_work(self):
        modified = self.candidate.replace("async fn exec() {}", "async fn exec() { skip_work(); }")
        with self.assertRaisesRegex(ValueError, "workload, helpers or reconciliation"):
            bench.prepare_fixtures(self.baseline, modified, instrument_missing=True)

    def test_metrics_require_one_passing_test_and_at_least_100_observations(self):
        metrics = "JOB-4 concurrency=8 samples=200 dispatch_p95_us=400 queue_wait_p95_us=500"
        output = (
            f"running 1 test\ntest {bench.TEST_NAME} ... {metrics}\nok\n"
            "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 5 filtered out"
        )
        self.assertEqual(
            bench.read_metrics(output),
            {"concurrency": 8, "samples": 200, "dispatch_p95_us": 400, "queue_wait_p95_us": 500},
        )
        for invalid in (output + f"\n{metrics}", output.replace("running 1", "running 0"),
                        output.replace("samples=200", "samples=99"),
                        output.replace("0 failed", "1 failed")):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                bench.read_metrics(invalid)

    def test_comparison_uses_median_excludes_warmups_and_applies_exact_boundary(self):
        runs = [
            {"phase": phase, "number": number, "role": role, "concurrency": 8, "samples": 200,
             "dispatch_p95_us": 1 if phase == "warmup" else 100 if role == "baseline" else 110,
             "queue_wait_p95_us": 1 if phase == "warmup" else 100 if role == "baseline" else 111}
            for phase, number, role in bench.RUN_ORDER
        ]
        runs[-1]["dispatch_p95_us"] = 1000
        result = bench.compare(runs)
        self.assertEqual(result["dispatch_p95_us"]["candidate_median"], 110)
        self.assertTrue(result["dispatch_p95_us"]["within_110_percent_of_baseline"])
        self.assertFalse(result["queue_wait_p95_us"]["within_110_percent_of_baseline"])
        with self.assertRaisesRegex(ValueError, "five alternating"):
            bench.compare(runs[:-1])
        runs[-1]["concurrency"] = 7
        with self.assertRaisesRegex(ValueError, "must match"):
            bench.compare(runs)


if __name__ == "__main__":
    unittest.main()
