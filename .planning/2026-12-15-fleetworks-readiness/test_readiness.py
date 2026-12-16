"""Unit tests validating the official Fleetworks readiness Evidence Kit."""

from __future__ import annotations

import contextlib
import io
import json
import subprocess
import sys
import tempfile
import unittest
from hashlib import sha256
from pathlib import Path

KIT_DIR = Path(__file__).resolve().parent
if str(KIT_DIR) not in sys.path:
    sys.path.insert(0, str(KIT_DIR))

import readiness  # noqa: E402

SAMPLE_SHA = "a" * 40


def _blank_ledger() -> dict:
    gates = readiness.read(KIT_DIR / "gates.json")
    return {
        "revision": "",
        "blockers": None,
        "checks": {
            code: dict(status="unknown", revision="", reviewer="", evidence="", actual="")
            for component in gates.values() for code in component["checks"]
        },
    }


def _make_passing_ledger(*, include_extensions: bool = False) -> dict:
    data = _blank_ledger()
    data.update(revision=SAMPLE_SHA, blockers=[])
    for code, row in data["checks"].items():
        if include_extensions or not code.endswith("-6"):
            row.update(
                revision=SAMPLE_SHA,
                status="pass",
                reviewer="simulation",
                actual="10/10",
                evidence="reports/sim.md",
            )
    return data


class OfficialReadinessKitTest(unittest.TestCase):
    def test_gates_sha256_matches_expected(self) -> None:
        digest = sha256((KIT_DIR / "gates.json").read_bytes()).hexdigest()
        self.assertEqual(digest, readiness.EXPECTED)
        gates = readiness.read(KIT_DIR / "gates.json")
        self.assertEqual(len(gates), 11)
        for comp in gates.values():
            checks = comp["checks"]
            self.assertEqual(len(checks), 6)
            self.assertEqual(sum(g["points"] for g in checks.values()), 100)

    def test_blank_ledger_returns_incomplete(self) -> None:
        ledger = _blank_ledger()
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = readiness.assess(ledger)
        self.assertEqual(rc, 1)
        self.assertIn("Minimum recorded points unassessed | INCOMPLETE", buf.getvalue())

    def test_mandatory_pass_returns_zero(self) -> None:
        ledger = _make_passing_ledger(include_extensions=False)
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = readiness.assess(ledger)
        self.assertEqual(rc, 0)
        self.assertIn("Minimum recorded points 90 | CRITERIA RECORDED", buf.getvalue())

    def test_all_pass_with_extensions_returns_zero_at_100(self) -> None:
        ledger = _make_passing_ledger(include_extensions=True)
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = readiness.assess(ledger)
        self.assertEqual(rc, 0)
        self.assertIn("Minimum recorded points 100 | CRITERIA RECORDED", buf.getvalue())

    def test_blockers_block_release(self) -> None:
        ledger = _make_passing_ledger()
        ledger["blockers"] = ["test blocker"]
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(readiness.assess(ledger), 1)

    def test_mandatory_blocked_cannot_be_offset_by_extension(self) -> None:
        ledger = _make_passing_ledger()
        ledger["checks"]["JOB-6"].update(ledger["checks"]["JOB-5"])
        ledger["checks"]["JOB-5"]["status"] = "blocked"
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(readiness.assess(ledger), 1)

    def test_pass_missing_required_fields_raises_value_error(self) -> None:
        for field in ("revision", "reviewer", "actual", "evidence"):
            with self.subTest(field=field):
                ledger = _make_passing_ledger()
                ledger["checks"]["VAL-1"][field] = ""
                with contextlib.redirect_stdout(io.StringIO()):
                    with self.assertRaises(ValueError):
                        readiness.assess(ledger)

    def test_stale_or_placeholder_pass_rejected_even_on_extension(self) -> None:
        for field, value in (
            ("revision", "b" * 40),
            ("evidence", " Pending "),
            ("actual", "TBD"),
            ("reviewer", "unknown"),
        ):
            with self.subTest(field=field), contextlib.redirect_stdout(io.StringIO()):
                ledger = _make_passing_ledger(include_extensions=True)
                ledger["checks"]["VIG-6"][field] = value
                with self.assertRaisesRegex(ValueError, "VIG-6 incomplete or stale pass"):
                    readiness.assess(ledger)

    def test_untriaged_blockers_cannot_qualify_complete_ledger(self) -> None:
        ledger = _make_passing_ledger(include_extensions=True)
        ledger["blockers"] = None
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(readiness.assess(ledger), 1)

    def test_duplicate_status_cannot_overwrite_a_failed_gate(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            ledger = Path(tmp) / "ledger.json"
            ledger.write_text(
                '{"checks":{"VAL-1":{"status":"fail","status":"pass"}}}',
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ValueError, "Duplicate key status"):
                readiness.read(ledger)

    def test_missing_gate_raises_value_error(self) -> None:
        ledger = _make_passing_ledger()
        del ledger["checks"]["UI-3"]
        with contextlib.redirect_stdout(io.StringIO()):
            with self.assertRaises(ValueError):
                readiness.assess(ledger)

    def test_tracked_ledger_is_valid_and_development_counts_reconcile(self) -> None:
        ledger = readiness.read(KIT_DIR / "ledger.json")
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertIn(readiness.assess(ledger), (0, 1))
        results = readiness.read(KIT_DIR / "development-results.json")
        for command in results["commands"]:
            self.assertEqual(command["passed"], len(command["tests"]))
            self.assertEqual(command["exit"], 0)
        for code, row in ledger["checks"].items():
            if row["evidence"].endswith("/development-results.json"):
                self.assertEqual(row["revision"], results["revision"], code)
                self.assertNotEqual(row["status"], "pass", code)

    def test_cli_exit_codes(self) -> None:
        script = str(KIT_DIR / "readiness.py")
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            blank = tmp_path / "blank.json"
            blank.write_text(json.dumps(_blank_ledger()), encoding="utf-8")
            res_blank = subprocess.run(
                [sys.executable, script, str(blank)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res_blank.returncode, 1)
            self.assertIn("INCOMPLETE", res_blank.stdout)

            passing = tmp_path / "pass.json"
            passing.write_text(json.dumps(_make_passing_ledger()), encoding="utf-8")
            res_pass = subprocess.run(
                [sys.executable, script, str(passing)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res_pass.returncode, 0)
            self.assertIn("CRITERIA RECORDED", res_pass.stdout)

            bad = tmp_path / "bad.json"
            bad.write_text("{not json", encoding="utf-8")
            res_bad = subprocess.run(
                [sys.executable, script, str(bad)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res_bad.returncode, 2)
            self.assertIn("Invalid ledger:", res_bad.stderr)


if __name__ == "__main__":
    unittest.main()
