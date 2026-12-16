"""Unit tests for the VAL-1 / VAL-2 split and cluster-hash leak auditor."""

from __future__ import annotations

import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import audit_splits

EVAL_DIR = Path(__file__).resolve().parent
AUDIT_COMMAND = [sys.executable, "-B", str(EVAL_DIR / "audit_splits.py")]


class StudioSplitAuditTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def _write_json(self, name: str, payload: object) -> Path:
        path = self.root / name
        path.write_text(json.dumps(payload, indent=2), encoding="utf-8")
        return path

    def _studio_dev_panel(self) -> dict:
        return {
            "schema": "sampled-task-qualification-v2",
            "status": "dev",
            "sources": {
                "dev-src-1": {
                    "url": "https://dev.example/nyc-tlc",
                    "original_sha256": "1" * 64,
                }
            },
            "cases": [
                {
                    "id": "dev-1",
                    "partition": "development",
                    "source": "dev-src-1",
                    "family": "dev_transport",
                    "cluster": "entity-cluster-dev-1",
                    "input_sha256": "2" * 64,
                    "time_period": "2024-Q1",
                    "device_session": "dev-session-001",
                }
            ],
        }

    def _studio_sealed_panel(self, **case_overrides) -> dict:
        case = {
            "id": "sealed-1",
            "partition": "sealed_test",
            "source": "sealed-src-1",
            "family": "sealed_energy",
            "cluster": "entity-cluster-sealed-1",
            "input_sha256": "3" * 64,
            "time_period": "2025-Q4",
            "device_session": "sealed-session-999",
        }
        case.update(case_overrides)
        return {
            "schema": "sampled-task-qualification-v2",
            "status": "sealed",
            "sources": {
                "sealed-src-1": {
                    "url": "https://sealed.example/neso-demand",
                    "original_sha256": "4" * 64,
                }
            },
            "cases": [case],
        }

    def test_clean_studio_panel_against_repo_dev_manifests_passes(self):
        sealed = self._write_json("sealed.json", self._studio_sealed_panel())
        dev_paths = [
            EVAL_DIR / "manifest.json",
            EVAL_DIR / "qualification-v2" / "manifest.json",
            self._write_json("dev.json", self._studio_dev_panel()),
        ]
        report = audit_splits.audit_splits(dev_paths, [sealed])
        self.assertTrue(report["passed"], report)
        self.assertEqual(report["leak_count"], 0)
        self.assertEqual(report["integrity_errors"], [])
        for dim in audit_splits.DIMENSIONS:
            self.assertEqual(report["summary"][dim]["overlaps"], 0)
            self.assertGreater(report["summary"][dim]["dev_hashes"], 0)
            self.assertGreater(report["summary"][dim]["sealed_hashes"], 0)

    def test_empty_hashes_fail_cli_even_without_overlap(self):
        dev = self._write_json("dev.json", {"cases": [{"id": "dev-1", "partition": "development"}]})
        sealed = self._write_json("sealed.json", {"cases": [{"id": "eval-1", "partition": "sealed_test"}]})
        run = subprocess.run(
            [*AUDIT_COMMAND, "--format", "studio", "--dev", str(dev), "--sealed", str(sealed)],
            capture_output=True, text=True, check=False,
        )
        self.assertEqual(run.returncode, 1, run.stderr + run.stdout)
        report = json.loads(run.stdout)
        self.assertEqual(report["leak_count"], 0)
        self.assertFalse(report["passed"])
        for case in ("dev-1", "eval-1"):
            self.assertTrue(any(case in error and "source" in error for error in report["integrity_errors"]))

    def test_studio_supplemental_manifests_alone_cannot_establish_coverage(self):
        sealed = self._write_json("sealed.json", self._studio_sealed_panel())
        report = audit_splits.audit_splits([EVAL_DIR / "manifest.json"], [sealed])
        self.assertFalse(report["passed"])
        self.assertTrue(any("dev split" in error for error in report["integrity_errors"]))

    def test_studio_partial_case_fails_alongside_complete_case(self):
        dev = self._write_json("dev.json", self._studio_dev_panel())
        panel = self._studio_sealed_panel()
        panel["cases"].append(dict(panel["cases"][0], id="partial", time_period=[" ", None]))
        sealed = self._write_json("sealed.json", panel)
        report = audit_splits.audit_splits([dev], [sealed])
        self.assertFalse(report["passed"])
        self.assertTrue(any("partial" in e and "time_period" in e for e in report["integrity_errors"]))

    def test_studio_leaks_detected_for_every_dimension(self):
        dev = self._write_json("dev.json", self._studio_dev_panel())
        cases = [
            ("source", {"input_sha256": "2" * 64}),
            ("source", {"family": "dev_transport"}),
            ("entity", {"cluster": "entity-cluster-dev-1"}),
            ("time_period", {"time_period": "2024-Q1"}),
            ("device_session", {"device_session": "dev-session-001"}),
        ]
        for expected_dim, overrides in cases:
            with self.subTest(dimension=expected_dim, overrides=overrides):
                sealed = self._write_json(f"sealed-{expected_dim}.json", self._studio_sealed_panel(**overrides))
                report = audit_splits.audit_splits([dev], [sealed])
                self.assertFalse(report["passed"])
                self.assertGreaterEqual(report["leak_count"], 1)
                dims = {leak["dimension"] for leak in report["leaks"]}
                self.assertIn(expected_dim, dims)

    def test_studio_sealed_integrity_rejects_non_sealed_partition_and_duplicate_id(self):
        dev = self._write_json("dev.json", self._studio_dev_panel())
        bad_panel = self._studio_sealed_panel(partition="development")
        bad_panel["cases"].append(dict(bad_panel["cases"][0]))
        sealed = self._write_json("bad-sealed.json", bad_panel)
        report = audit_splits.audit_splits([dev], [sealed])
        self.assertFalse(report["passed"])
        self.assertTrue(any("non-sealed partition" in e for e in report["integrity_errors"]))
        self.assertTrue(any("duplicate sealed case id" in e for e in report["integrity_errors"]))

    def test_studio_sealed_case_ids_are_unique_across_files(self):
        dev = self._write_json("dev.json", self._studio_dev_panel())
        first = self._write_json("first.json", self._studio_sealed_panel())
        second = self._write_json("second.json", self._studio_sealed_panel(input_sha256="5" * 64))
        report = audit_splits.audit_splits([dev], [first, second])
        self.assertFalse(report["passed"])
        self.assertEqual(report["leak_count"], 0)
        self.assertTrue(any("first.json" in e and "second.json" in e and "duplicate sealed case id" in e
                            for e in report["integrity_errors"]))

    def test_studio_qualification_panel_requires_declared_identity(self):
        dev = self._write_json("dev.json", self._studio_dev_panel())
        for override, message in (
            ({"partition": None}, "non-sealed partition"),
            ({"id": None}, "missing sealed case id"),
            ({"source": "unknown-source"}, "missing original source hash"),
            ({"input_sha256": "unknown-input"}, "missing processed input hash"),
            ({"family": None}, "missing source family"),
            ({"cluster": None, "entity": "sealed-entity"}, "missing dependency cluster"),
        ):
            with self.subTest(override=override):
                sealed = self._write_json("sealed.json", self._studio_sealed_panel(**override))
                report = audit_splits.audit_splits([dev], [sealed])
                self.assertFalse(report["passed"])
                self.assertTrue(any(message in e for e in report["integrity_errors"]))

    def test_studio_sealed_bytes_cannot_claim_independent_groups_across_files(self):
        dev = self._write_json("dev.json", self._studio_dev_panel())
        first = self._write_json("first.json", self._studio_sealed_panel())
        second = self._write_json("second.json", self._studio_sealed_panel(id="sealed-2"))
        self.assertTrue(audit_splits.audit_splits([dev], [first, second])["passed"])

        for overrides, message in (
            ({"cluster": "ENTITY-CLUSTER-SEALED-1"}, "identical input bytes to multiple clusters"),
            ({"family": "SEALED_ENERGY", "input_sha256": "8" * 64}, "identical source bytes to multiple families"),
        ):
            with self.subTest(overrides=overrides):
                panel = self._studio_sealed_panel(id="sealed-2", **overrides)
                panel["sources"]["different-source-id"] = panel["sources"].pop("sealed-src-1")
                panel["cases"][0]["source"] = "different-source-id"
                second = self._write_json("second.json", panel)
                report = audit_splits.audit_splits([dev], [first, second])
                self.assertFalse(report["passed"])
                self.assertTrue(any(message in error for error in report["integrity_errors"]))

    def test_receipt_only_binds_exact_files_and_omits_record_details(self):
        dev = self._write_json("private-development.json", self._studio_dev_panel())
        sealed = self._write_json("private-panel.json", self._studio_sealed_panel(family="dev_transport"))
        run = subprocess.run(
            [*AUDIT_COMMAND, "--dev", str(dev), "--sealed", str(sealed), "--receipt-only"],
            capture_output=True, text=True, check=False,
        )
        self.assertEqual(run.returncode, 1, run.stderr)
        receipt = json.loads(run.stdout)
        self.assertFalse(receipt["passed"])
        self.assertEqual(receipt["leak_count"], 1)
        self.assertEqual(receipt["sealed_unique_case_ids"]["studio"], 1)
        self.assertEqual(receipt["input_sha256"], {
            "dev": [hashlib.sha256(dev.read_bytes()).hexdigest()],
            "sealed": [hashlib.sha256(sealed.read_bytes()).hexdigest()],
        })
        for detail in (str(dev), str(sealed), "sealed-1", "dev_transport", "cluster_hash"):
            self.assertNotIn(detail, run.stdout)

    def test_duplicate_json_keys_cannot_hide_a_leaking_case(self):
        dev = self._write_json("dev.json", self._studio_dev_panel())
        panel = self._studio_sealed_panel()
        leaking_case = dict(panel["cases"][0], cluster="entity-cluster-dev-1")
        sealed = self.root / "sealed.json"
        sealed.write_text('{"cases":' + json.dumps([leaking_case]) + ',' + json.dumps(panel)[1:])
        run = subprocess.run(
            [*AUDIT_COMMAND, "--dev", str(dev), "--sealed", str(sealed)],
            capture_output=True, text=True, check=False,
        )
        self.assertEqual(run.returncode, 2, run.stderr + run.stdout)
        self.assertIn("duplicate key: cases", run.stderr)


class VigilSplitAuditTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def _write_jsonl(self, rel_path: str, rows: list[dict]) -> Path:
        path = self.root / rel_path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("\n".join(json.dumps(row) for row in rows) + "\n", encoding="utf-8")
        return path

    @staticmethod
    def _vigil_row(
        *,
        case_id: str,
        session_id: str,
        template_id: str,
        stratum: str = "rapid_requests",
        host: str = "host-alpha",
        source_id: str = "src-alpha",
        time_period: str = "2026-W01",
        device_id: str = "dev-alpha",
    ) -> dict:
        return {
            "case_id": case_id,
            "panel": "primary",
            "stratum": stratum,
            "session_id": session_id,
            "template_id": template_id,
            "source_id": source_id,
            "time_period": time_period,
            "device_id": device_id,
            "focus": {"id": 2, "at_ms": 2000, "host": host},
            "evidence_arrivals": [
                {"id": 1, "at_ms": 1000, "session_id": session_id, "host": host},
            ],
        }

    def test_clean_vigil_directory_and_jsonl_passes_cli(self):
        dev = self._write_jsonl("dev/cases.jsonl", [
            self._vigil_row(
                case_id="dev-v1", session_id="sess-dev-1", template_id="tmpl-dev-1",
                host="workstation-dev-1", source_id="vigil-dev-src", time_period="2026-W01",
                device_id="mac-dev-1",
            )
        ])
        sealed_dir = self.root / "sealed_run"
        self._write_jsonl("sealed_run/cases.jsonl", [
            self._vigil_row(
                case_id="sealed-v1", session_id="sess-sealed-1", template_id="tmpl-sealed-1",
                host="workstation-sealed-1", source_id="vigil-sealed-src", time_period="2026-W40",
                device_id="linux-sealed-1",
            )
        ])
        out_path = self.root / "report.json"
        run = subprocess.run(
            [*AUDIT_COMMAND, "--dev", str(dev), "--sealed", str(sealed_dir), "--output", str(out_path)],
            capture_output=True, text=True, check=False,
        )
        self.assertEqual(run.returncode, 0, run.stderr + run.stdout)
        report = json.loads(out_path.read_text(encoding="utf-8"))
        self.assertTrue(report["passed"])
        self.assertEqual(report["leak_count"], 0)

    def test_vigil_nested_evidence_cannot_mask_another_incomplete_case(self):
        dev = self._vigil_row(case_id="dev", session_id="dev-session", template_id="dev-template")
        partial = dict(dev, case_id="partial", focus={}, evidence_arrivals=[])
        template_only = dict(dev, case_id="template-only", session_id=None, device_id=None, evidence_arrivals=[])
        sealed = self._vigil_row(
            case_id="sealed", session_id="s-session", template_id="s-template",
            host="sealed-host", source_id="sealed-source", time_period="2026-W02", device_id="s-device",
        )
        report = audit_splits.audit_splits(
            [self._write_jsonl("dev.jsonl", [dev, partial, template_only])],
            [self._write_jsonl("sealed.jsonl", [sealed])],
        )
        self.assertFalse(report["passed"])
        self.assertEqual(report["leak_count"], 0)
        self.assertTrue(any("partial" in e and "entity" in e for e in report["integrity_errors"]))
        self.assertTrue(any("template-only" in e and "device_session" in e for e in report["integrity_errors"]))

    def test_vigil_leaks_exit_nonzero_across_all_four_dimensions(self):
        dev = self._write_jsonl("dev.jsonl", [
            self._vigil_row(
                case_id="dev-v1", session_id="sess-dev-1", template_id="tmpl-dev-1",
                host="shared-host", source_id="shared-src", time_period="2026-W10",
                device_id="shared-device",
            )
        ])
        leak_variants = [
            ("source", dict(source_id="shared-src")),
            ("entity", dict(host="shared-host")),
            ("time_period", dict(time_period="2026-W10")),
            ("device_session", dict(session_id="sess-dev-1")),
            ("device_session", dict(template_id="tmpl-dev-1")),
            ("device_session", dict(device_id="shared-device")),
        ]
        for expected_dim, overrides in leak_variants:
            with self.subTest(dimension=expected_dim, overrides=overrides):
                params = dict(
                    case_id="sealed-v1", session_id="sess-sealed-1", template_id="tmpl-sealed-1",
                    host="sealed-host", source_id="sealed-src", time_period="2026-W45",
                    device_id="sealed-device",
                )
                params.update(overrides)
                sealed = self._write_jsonl(f"sealed-{expected_dim}.jsonl", [self._vigil_row(**params)])
                run = subprocess.run(
                    [*AUDIT_COMMAND, "--dev", str(dev), "--sealed", str(sealed)],
                    capture_output=True, text=True, check=False,
                )
                self.assertEqual(run.returncode, 1, run.stderr + run.stdout)
                report = json.loads(run.stdout)
                self.assertFalse(report["passed"])
                self.assertIn(expected_dim, {leak["dimension"] for leak in report["leaks"]})

    def test_vigil_within_sealed_session_reuse_and_cross_stratum_template_fail(self):
        dev = self._write_jsonl("dev.jsonl", [
            self._vigil_row(case_id="dev-v1", session_id="sess-dev", template_id="tmpl-dev")
        ])
        sealed = self._write_jsonl("sealed.jsonl", [
            self._vigil_row(
                case_id="s-1", session_id="sess-dup", template_id="tmpl-shared",
                stratum="rapid_requests", host="h1", source_id="src1", time_period="2026-W41", device_id="d1",
            ),
            self._vigil_row(
                case_id="s-2", session_id="sess-dup", template_id="tmpl-shared",
                stratum="competing_hosts", host="h2", source_id="src2", time_period="2026-W42", device_id="d2",
            ),
        ])
        report = audit_splits.audit_splits([dev], [sealed])
        self.assertFalse(report["passed"])
        self.assertTrue(any("multiple primary cases" in e for e in report["integrity_errors"]))
        self.assertTrue(any("spans multiple strata" in e for e in report["integrity_errors"]))

    def test_vigil_checks_case_session_and_template_identity_across_sealed_files(self):
        dev = self._write_jsonl("dev.jsonl", [
            self._vigil_row(case_id="dev-v1", session_id="sess-dev", template_id="tmpl-dev")
        ])
        first = self._vigil_row(
            case_id="same-case", session_id="same-session", template_id="same-template",
            stratum="rapid_requests", host="h1", source_id="src1", time_period="2026-W41", device_id="d1",
        )
        second = self._vigil_row(
            case_id="same-case", session_id=" SAME-SESSION ", template_id="SAME-TEMPLATE",
            stratum="competing_hosts", host="h2", source_id="src2", time_period="2026-W42", device_id="d2",
        )
        report = audit_splits.audit_splits([dev], [
            self._write_jsonl("first.jsonl", [first]), self._write_jsonl("second.jsonl", [second]),
        ])
        self.assertFalse(report["passed"])
        self.assertEqual(report["leak_count"], 0)
        self.assertEqual(report["receipt"]["sealed_unique_case_ids"]["vigil"], 1)
        self.assertEqual(report["receipt"]["sealed_unique_vigil_primary_sessions"], 1)
        self.assertTrue(any("duplicate sealed Vigil case_id" in e for e in report["integrity_errors"]))
        self.assertTrue(any("multiple primary cases" in e for e in report["integrity_errors"]))
        self.assertTrue(any("spans multiple strata" in e for e in report["integrity_errors"]))

    def test_malformed_input_exits_with_code_2(self):
        bad = self.root / "empty.jsonl"
        bad.write_text("", encoding="utf-8")
        run = subprocess.run(
            [*AUDIT_COMMAND, "--dev", str(bad), "--sealed", str(bad)],
            capture_output=True, text=True, check=False,
        )
        self.assertEqual(run.returncode, 2)


if __name__ == "__main__":
    unittest.main()
