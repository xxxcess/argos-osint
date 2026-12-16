"""Boundary tests for the additional VIG-2 readiness criteria."""

import hashlib
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

from holdout_v2 import STRATA
from readiness_vigil import summarize

NATIVE_WAIT = "No additional local check selected. Resume on new evidence."


class VigilReadinessTests(unittest.TestCase):
    def setUp(self):
        self.manifest = {key + "_sha256": "a" * 64 for key in (
            "cases", "runtime", "checkpoint", "predictions", "label_policy",
            "evaluator", "capability_profiles",
        )}
        self.report = dict(panel_gates_passed=True, primary=3200, singleton_wait=256,
                           macro_preferred=.95, missed={"rate": .05}, unnecessary={"rate": .02},
                           violations={"supported": [], "causal": [], "result_ok": []})
        self.cases = {f"control-{i}": dict(panel="contract", focus={"kind": "gap"})
                      for i in range(256)}
        self.predictions = {case_id: dict(selected="wait", related=[], result=None)
                            for case_id in self.cases}

    def summarize(self, **report_overrides):
        return summarize(self.manifest, {**self.report, **report_overrides}, self.cases, self.predictions)

    def test_inclusive_limits_and_independent_grader(self):
        self.assertTrue(self.summarize()["passed"])
        for key, value in (("panel_gates_passed", False), ("primary", 3199),
                           ("singleton_wait", 255), ("macro_preferred", .94999),
                           ("missed", {"rate": .0501}), ("unnecessary", {"rate": .0201})):
            with self.subTest(key=key):
                self.assertFalse(self.summarize(**{key: value})["passed"])

    def test_failures_are_counted_without_disclosing_case_ids(self):
        self.manifest["note"] = "private"
        for key in self.report["violations"]:
            with self.subTest(key=key):
                self.report["violations"][key] = ["private"]
                result = self.summarize()
                self.assertFalse(result["passed"])
                self.assertEqual(result["violations"][key], 1)
                self.assertNotIn("private", json.dumps(result))
                self.report["violations"][key] = []

    def test_wait_control_requires_a_correct_recorded_outcome(self):
        self.cases["control-0"]["focus"]["kind"] = "file"
        self.predictions["control-0"]["result"] = NATIVE_WAIT
        self.predictions["control-1"]["result"] = ""
        self.assertEqual(self.summarize()["singleton_wait_correct"], 256)
        invalid = (
            ("control-0", dict(selected="wait", related=[])),
            ("control-0", dict(selected="wait", related=[], result=None)),
            ("control-0", dict(selected="wait", related=[1], result=NATIVE_WAIT)),
            ("control-1", dict(selected="wait", related=[], result="Unrelated private result")),
        )
        for case_id, prediction in invalid:
            with self.subTest(case_id=case_id, prediction=prediction):
                original = self.predictions[case_id]
                self.predictions[case_id] = prediction
                result = self.summarize()
                self.assertFalse(result["passed"])
                self.assertEqual(result["singleton_wait_correct"], 255)
                self.assertEqual(result["violations"]["wait_result"], 1)
                self.assertNotIn("control-", json.dumps(result))
                self.assertNotIn("private", json.dumps(result))
                self.predictions[case_id] = original

    def test_cli_checks_wait_results_even_when_frozen_grader_passes(self):
        cases = []
        predictions = []
        for stratum in (*STRATA, "contract"):
            contract = stratum == "contract"
            for index in range(256 if contract else 400):
                case_id = f"synthetic-{stratum}-{index}"
                focus = dict(id=2, at_ms=100, kind="gap" if contract else "request", host="test.invalid")
                actions = ["wait"] if contract else ["link_host", "destination", "review_job", "wait"]
                positive = "link_host" if stratum == "competing_hosts" else "review_job"
                selected = positive if not contract and index % 2 else "wait"
                oracles = {action: dict(related=[], result_contains=["Synthetic result"])
                           for action in actions if action != "wait"}
                cases.append(dict(case_id=case_id, session_id=case_id,
                                  template_id=f"{stratum}-{index // 10}",
                                  panel="contract" if contract else "primary", stratum=stratum,
                                  focus=focus, eligible=actions, acceptable=[selected], preferred=selected,
                                  evidence_arrivals=[], result_oracles=oracles))
                result = NATIVE_WAIT if selected == "wait" else "Synthetic result"
                predictions.append(dict(case_id=case_id, eligible=actions, selected=selected,
                                        related=[], result=None if contract else result))

        scorer = Path(__file__).with_name("holdout_v2.py")
        self.manifest.update(schema="watch-independent-v2", candidate_frozen_before_open=True,
                             evaluator_sha256=hashlib.sha256(scorer.read_bytes()).hexdigest())
        with TemporaryDirectory() as directory:
            root = Path(directory)
            for expected_code, wait_result in ((0, NATIVE_WAIT), (1, "Unrelated private result")):
                with self.subTest(expected_code=expected_code):
                    predictions[0]["result"] = wait_result
                    for name, data in (("cases", cases), ("predictions", predictions)):
                        payload = "".join(json.dumps(row) + "\n" for row in data).encode()
                        (root / f"{name}.jsonl").write_bytes(payload)
                        self.manifest[f"{name}_sha256"] = hashlib.sha256(payload).hexdigest()
                    (root / "manifest.json").write_text(json.dumps(self.manifest), encoding="utf-8")
                    completed = subprocess.run(
                        [sys.executable, "-B", str(scorer.with_name("readiness_vigil.py")), directory],
                        check=False, capture_output=True, text=True,
                    )
                    self.assertEqual(completed.returncode, expected_code, completed.stderr)
                    result = json.loads(completed.stdout)
                    self.assertTrue(result["sealed_grader_passed"])
                    self.assertEqual(result["singleton_wait_correct"], 256)
                    self.assertEqual(result["violations"]["wait_result"], expected_code)
                    self.assertNotIn("synthetic-", completed.stdout)
                    self.assertNotIn("private", completed.stdout)
