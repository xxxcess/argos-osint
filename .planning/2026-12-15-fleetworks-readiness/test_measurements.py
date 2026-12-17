"""Recompute the tracked development measurements without changing the scorer."""
import json
import statistics
import unittest
from pathlib import Path

KIT = Path(__file__).resolve().parent
BASELINE = "1ad266162ed77597ac8ef3e1fa0a1ba170afb47c"


class MeasurementContracts(unittest.TestCase):
    def p95(self, samples, count):
        self.assertEqual(len(samples), count)
        self.assertTrue(all(type(value) is int and value > 0 for value in samples))
        return sorted(samples)[count * 95 // 100 - 1]

    def test_scheduler_pairs(self):
        for name, revision, expected in (
            ("scheduler-comparison.json", "a21b4697fd2c848ff3f3bb9250a11a1760c8e3aa", False),
            ("queued-admission-samples.json", "727565c1bf15049e5819adc2e9f3a68cf399c294", True),
        ):
            with self.subTest(name=name):
                report = json.loads((KIT / name).read_text(encoding="utf-8"))
                env = report["environment"]
                self.assertEqual(env["baseline_sha"], BASELINE)
                self.assertEqual(env["candidate_sha"], revision)
                self.assertEqual(env["fixture"], "2fe2afb0bc8ed96544db04df47fb75fcba7808dec4e5cb0c8f0e23f821eec5b4")
                runs = report["runs"]
                sides = ("baseline", "candidate")
                self.assertEqual([(r["trial"], r["name"]) for r in runs],
                                 [(i, side) for i in range(6) for side in sides])
                for run in runs:
                    self.assertEqual(run["exit"], 0)
                    self.assertEqual(run["restart"], {"terminal_jobs": 200, "pages": 9})
                    self.assertRegex(run["sha256"], r"^[0-9a-f]{64}$")
                for metric in ("dispatch", "queue_wait"):
                    for run in runs:
                        self.assertEqual(run[metric], self.p95(run[metric + "_by_job_us"], 200))
                    # Trial zero warms each executable and is excluded from the medians.
                    medians = {}
                    for side in sides:
                        medians[side] = statistics.median(
                            r[metric] for r in runs if r["name"] == side and r["trial"] > 0
                        )
                        self.assertEqual(report["summary"][side][metric], medians[side])
                    passed = 10 * medians["candidate"] <= 11 * medians["baseline"]
                    self.assertIs(report["summary"]["within_limit"][metric], passed)
                    self.assertIs(passed, expected if metric == "queue_wait" else True)

    def test_saved_source_opens(self):
        report = json.loads((KIT / "source-open-results.json").read_text(encoding="utf-8"))
        self.assertEqual(report["fixture_sha256"], "26502aab79e900961ae6cd08ec3e0ee1e4c8f0af9766b7f1b0a95abb1d71137d")
        expected = [(dataset, row * (48000 // 51)) for row in range(1, 51) for dataset in range(2)]
        base, candidate = report["baseline"], report["candidate"]
        integration = report["integration"]
        for run, revision in (
            (base, BASELINE),
            (candidate, "05048439b15c1e7160e4a1f8d16d917dfedb91d6"),
            (integration, "23f39456b69ed8603478c484b7f3f2fa40b5efdc"),
        ):
            for digest in ("companion_sha256", "test_sha256"):
                self.assertRegex(run[digest], r"^[a-f0-9]{64}$")
            self.assertEqual(run["source_revision"], revision)
            self.assertEqual(run["workload"], "embedded-csv-spectrum-48k-x2-50-refs-v1")
            self.assertEqual(run["target"], "linux-x86_64")
            self.assertEqual(run["restarts"], 1)
            self.assertEqual(run["rows_per_dataset"], 48000)
            samples = run["samples"]
            self.assertEqual([(s["dataset"], s["row"]) for s in samples], expected)
            self.assertEqual(run["p95_ns"], self.p95([s["elapsed_ns"] for s in samples], 100))
        self.assertIsNone(base["baseline_p95_ns"])
        for measured in (candidate, integration):
            self.assertEqual(measured["baseline_p95_ns"], base["p95_ns"])
            self.assertLessEqual(measured["p95_ns"] * 10, base["p95_ns"] * 11)
