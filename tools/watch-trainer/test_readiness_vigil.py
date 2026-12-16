"""Boundary tests for the additional VIG-2 readiness criteria."""

import json
import unittest

from readiness_vigil import summarize


class VigilReadinessTests(unittest.TestCase):
    def setUp(self):
        self.manifest = {key + "_sha256": "a" * 64 for key in (
            "cases", "runtime", "checkpoint", "predictions", "label_policy",
            "evaluator", "capability_profiles",
        )}
        self.report = dict(panel_gates_passed=True, primary=3200, singleton_wait=256,
                           macro_preferred=.95, missed={"rate": .05}, unnecessary={"rate": .02},
                           violations={"supported": [], "causal": [], "result_ok": []})

    def test_inclusive_limits_and_independent_grader(self):
        self.assertTrue(summarize(self.manifest, self.report)["passed"])
        for key, value in (("panel_gates_passed", False), ("primary", 3199),
                           ("singleton_wait", 255), ("macro_preferred", .94999),
                           ("missed", {"rate": .0501}), ("unnecessary", {"rate": .0201})):
            with self.subTest(key=key):
                self.assertFalse(summarize(self.manifest, {**self.report, key: value})["passed"])

    def test_failures_are_counted_without_disclosing_case_ids(self):
        self.manifest["note"] = "private"
        for key in self.report["violations"]:
            with self.subTest(key=key):
                self.report["violations"][key] = ["private"]
                result = summarize(self.manifest, self.report)
                self.assertFalse(result["passed"])
                self.assertEqual(result["violations"][key], 1)
                self.assertNotIn("private", json.dumps(result))
                self.report["violations"][key] = []
