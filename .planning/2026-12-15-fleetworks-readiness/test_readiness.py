"""Unit tests for the Fleetworks readiness Evidence Kit checker."""

from __future__ import annotations

import copy
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

KIT_DIR = Path(__file__).resolve().parent
if str(KIT_DIR) not in sys.path:
    sys.path.insert(0, str(KIT_DIR))

import readiness  # noqa: E402

SAMPLE_SHA = "155ba3d0d5297589fdfb75849a0bc2be66fcf418"
OTHER_SHA = "aeb2333c04acaa6b95b8d1f58bd1dfa5548591e5"


def _make_passing_ledger(
    *,
    include_extensions: bool = False,
    revision: str = SAMPLE_SHA,
) -> dict:
    _, components = readiness.load_gates(KIT_DIR / "gates.json")
    gates = {}
    for comp in components:
        for gate in comp.gates:
            if gate.mandatory or include_extensions:
                gates[gate.id] = {
                    "status": "pass",
                    "revision": revision,
                    "reviewer": "qa-lead",
                    "report": f"reports/{gate.id.lower()}.md",
                    "actual": "verified 100/100",
                }
            else:
                gates[gate.id] = {
                    "status": "unknown",
                    "revision": "",
                    "reviewer": "",
                    "report": "",
                    "actual": "",
                }
    return {
        "schema_version": "1.0",
        "revision": revision,
        "blockers_reviewed": True,
        "blockers": [],
        "gates": gates,
    }


class ReadinessKitTest(unittest.TestCase):
    def setUp(self) -> None:
        self.threshold, self.components = readiness.load_gates(KIT_DIR / "gates.json")

    def test_gates_schema_matches_spec(self) -> None:
        self.assertEqual(self.threshold, 90)
        self.assertEqual(len(self.components), 11)
        expected_ids = ["VAL", "JOB", "ING", "STU", "EVD", "VIG", "MOD", "AST", "BBK", "UI", "PKG"]
        self.assertEqual([c.id for c in self.components], expected_ids)
        for comp in self.components:
            self.assertEqual(len(comp.gates), 6)
            mandatory = [g for g in comp.gates if g.mandatory]
            extensions = [g for g in comp.gates if not g.mandatory]
            self.assertEqual([g.points for g in mandatory], [25, 20, 20, 15, 10])
            self.assertEqual([g.points for g in extensions], [10])
            self.assertEqual(sum(g.points for g in comp.gates), 100)

    def test_blank_ledger_exits_incomplete_with_zero_scores(self) -> None:
        ledger = json.loads((KIT_DIR / "ledger.json").read_text(encoding="utf-8"))
        ev = readiness.evaluate_ledger(ledger, self.components, self.threshold)
        self.assertFalse(ev.passed)
        self.assertEqual(ev.minimum_score, 0)
        self.assertEqual(len(ev.components), 11)
        for comp in ev.components:
            self.assertEqual(comp.total_score, 0)
            self.assertFalse(comp.mandatory_passed)
        report = readiness.format_report(ev)
        self.assertIn("Minimum component score: 0/100", report)
        self.assertIn("Verdict: INCOMPLETE / BLOCKED", report)

    def test_all_mandatory_pass_exits_zero_at_90(self) -> None:
        ledger = _make_passing_ledger(include_extensions=False)
        ev = readiness.evaluate_ledger(ledger, self.components, self.threshold)
        self.assertTrue(ev.passed)
        self.assertEqual(ev.minimum_score, 90)
        self.assertEqual(len(ev.problems), 0)

    def test_all_mandatory_and_extensions_pass_at_100(self) -> None:
        ledger = _make_passing_ledger(include_extensions=True)
        ev = readiness.evaluate_ledger(ledger, self.components, self.threshold)
        self.assertTrue(ev.passed)
        self.assertEqual(ev.minimum_score, 100)

    def test_failed_mandatory_blocks_even_with_extension_points(self) -> None:
        # 25+20+20+15+0 (mandatory) + 10 (extension) = 90 total points, but mandatory gate 5 failed!
        ledger = _make_passing_ledger(include_extensions=True)
        ledger["gates"]["JOB-5"]["status"] = "fail"
        ev = readiness.evaluate_ledger(ledger, self.components, self.threshold)
        self.assertFalse(ev.passed)
        job_res = next(c for c in ev.components if c.spec.id == "JOB")
        self.assertEqual(job_res.total_score, 90)
        self.assertFalse(job_res.mandatory_passed)
        self.assertTrue(any("JOB-5" in p for p in ev.problems))

    def test_failed_extension_remains_visible_without_blocking(self) -> None:
        ledger = _make_passing_ledger(include_extensions=False)
        ledger["gates"]["VIG-6"]["status"] = "fail"
        ev = readiness.evaluate_ledger(ledger, self.components, self.threshold)
        self.assertTrue(ev.passed)
        self.assertEqual(ev.minimum_score, 90)
        self.assertTrue(any("VIG-6" in w for w in ev.extension_warnings))
        report = readiness.format_report(ev)
        self.assertIn("VIG-6: extension gate is fail", report)

    def test_blockers_prevent_pass(self) -> None:
        ledger = _make_passing_ledger()
        ledger["blockers"] = [{"id": "BLK-1", "severity": "high", "summary": "Duplicate publication on crash"}]
        ev = readiness.evaluate_ledger(ledger, self.components, self.threshold)
        self.assertFalse(ev.passed)
        self.assertEqual(len(ev.blockers), 1)

    def test_unreviewed_blockers_prevent_pass(self) -> None:
        ledger = _make_passing_ledger()
        ledger["blockers_reviewed"] = False
        ev = readiness.evaluate_ledger(ledger, self.components, self.threshold)
        self.assertFalse(ev.passed)
        self.assertTrue(any("blockers_reviewed" in p for p in ev.problems))

    def test_pass_requires_matching_revision_and_evidence_fields(self) -> None:
        for mutation_name, mutate in [
            ("mismatched_revision", lambda g: g.__setitem__("revision", OTHER_SHA)),
            ("missing_reviewer", lambda g: g.__setitem__("reviewer", "")),
            ("missing_report", lambda g: g.__setitem__("report", "   ")),
            ("missing_actual", lambda g: g.__setitem__("actual", "")),
        ]:
            with self.subTest(mutation=mutation_name):
                ledger = _make_passing_ledger()
                mutate(ledger["gates"]["EVD-1"])
                ev = readiness.evaluate_ledger(ledger, self.components, self.threshold)
                self.assertFalse(ev.passed)
                evd = next(c for c in ev.components if c.spec.id == "EVD")
                self.assertEqual(evd.mandatory_score, 65)
                self.assertFalse(evd.mandatory_passed)

    def test_malformed_inputs_raise_error(self) -> None:
        base = _make_passing_ledger()
        cases = []

        bad_rev = copy.deepcopy(base)
        bad_rev["revision"] = "ABCDEF"
        cases.append(("short_uppercase_sha", bad_rev))

        bad_blockers = copy.deepcopy(base)
        bad_blockers["blockers"] = "none"
        cases.append(("blockers_not_list", bad_blockers))

        missing_gate = copy.deepcopy(base)
        del missing_gate["gates"]["PKG-5"]
        cases.append(("missing_gate", missing_gate))

        extra_gate = copy.deepcopy(base)
        extra_gate["gates"]["FOO-1"] = {"status": "unknown"}
        cases.append(("extra_gate", extra_gate))

        bad_status = copy.deepcopy(base)
        bad_status["gates"]["UI-1"]["status"] = "skipped"
        cases.append(("invalid_status", bad_status))

        bad_gate_type = copy.deepcopy(base)
        bad_gate_type["gates"]["UI-2"] = "pass"
        cases.append(("gate_not_object", bad_gate_type))

        for name, payload in cases:
            with self.subTest(case=name):
                with self.assertRaises(readiness.MalformedInputError):
                    readiness.evaluate_ledger(payload, self.components, self.threshold)

    def test_cli_exit_codes(self) -> None:
        script = str(KIT_DIR / "readiness.py")
        blank = str(KIT_DIR / "ledger.json")

        # Exit 1 on blank ledger
        res_blank = subprocess.run(
            [sys.executable, script, blank],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(res_blank.returncode, 1)
        self.assertIn("Minimum component score: 0/100", res_blank.stdout)

        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)

            # Exit 0 on passing ledger
            passing_path = tmp_path / "pass.json"
            passing_path.write_text(json.dumps(_make_passing_ledger()), encoding="utf-8")
            res_pass = subprocess.run(
                [sys.executable, script, str(passing_path)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res_pass.returncode, 0)
            self.assertIn("Minimum component score: 90/100", res_pass.stdout)
            self.assertIn("Verdict: PASS", res_pass.stdout)

            # Exit 2 on invalid JSON
            bad_path = tmp_path / "bad.json"
            bad_path.write_text("{not valid json", encoding="utf-8")
            res_bad = subprocess.run(
                [sys.executable, script, str(bad_path)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res_bad.returncode, 2)
            self.assertIn("ERROR (malformed input)", res_bad.stderr)


if __name__ == "__main__":
    unittest.main()
