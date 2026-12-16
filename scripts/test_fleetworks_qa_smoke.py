"""Offline checks for the packaged Assistant smoke diagnostics."""

import unittest

import fleetworks_qa_smoke as smoke


class GeneralOverviewChecksTests(unittest.TestCase):
    seed_source = {"kind": "job", "id": "private-fixture-job"}

    def findings(self):
        return [
            {"source": {"kind": "readiness", "id": "workstation_status_checks"},
             "label": "Workstation status checks", "text": "Private fixture readiness prose",
             "provenance": {"kind": "current"}},
            {"source": {"kind": "host_metric", "id": "resource_pressure"},
             "label": "API host resource pressure",
             "text": "On the API host, CPU is 10.0% (normal), memory is 20.0% (normal), and disk is 30.0% (normal).",
             "provenance": {"kind": "current"}},
            {"source": self.seed_source, "label": "Seed Actor Catalog",
             "text": "Seed Actor Catalog is running.", "provenance": {"kind": "current"}},
        ]

    def test_current_overview_passes_without_retaining_evidence_values(self):
        checks = smoke.general_overview_checks(self.findings(), self.seed_source)
        self.assertEqual(list(checks.values()), [True] * 8)

    def test_missing_citations_have_separate_failure_reasons(self):
        for index, expected in (
            (0, {"readiness_citation"}),
            (1, {"resource_pressure_citation", "resource_pressure_format"}),
            (2, {"one_seed_citation", "seed_reported_running"}),
        ):
            with self.subTest(index=index):
                findings = self.findings()
                findings.pop(index)
                checks = smoke.general_overview_checks(findings, self.seed_source)
                self.assertEqual({key for key, passed in checks.items() if not passed}, expected)

    def test_bad_pressure_job_state_and_log_are_distinguished(self):
        findings = self.findings()
        findings[1]["text"] = "On the API host, CPU is 10.0% (normal), memory is 20.0% (normal)."
        findings[2].update(text="Seed Actor Catalog is completed.", label="Job log recorded earlier")
        checks = smoke.general_overview_checks(findings, self.seed_source)
        self.assertEqual({key for key, passed in checks.items() if not passed},
                         {"resource_pressure_format", "seed_reported_running", "job_logs_excluded"})

    def test_duplicate_seed_unknown_kind_and_stale_findings_still_fail(self):
        findings = self.findings()
        findings.append(findings[-1])
        findings.append({"source": {"kind": "other", "id": "private-fixture-source"},
                         "provenance": {"kind": "retained"}, "label": "Other evidence"})
        checks = smoke.general_overview_checks(findings, self.seed_source)
        self.assertEqual({key for key, passed in checks.items() if not passed},
                         {"one_seed_citation", "seed_reported_running", "allowed_citation_kinds", "current_provenance"})


if __name__ == "__main__":
    unittest.main()
