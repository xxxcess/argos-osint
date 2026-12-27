"""Offline checks for the packaged Assistant smoke diagnostics."""

from contextlib import nullcontext
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import fleetworks_qa_smoke as smoke


class EmbeddedTreeTests(unittest.TestCase):
    def test_out_of_order_workers_remain_scoped_and_socket_checked(self):
        worker = Path("/test app") / smoke.pack.WORKER
        other = Path("/other") / worker.name
        rows = (f"30 20 {worker} --model-dir /data\n"
                f"40 10 {other} --model-dir /data\n"
                f"50 1 {worker} --model-dir /data\n"
                "20 10 helper\n10 1 host\n"
                f"60 10 {worker} --model-dir /data\n")
        for path, expected in ((worker, [30, 60]), (None, [30, 40, 60])):
            with self.subTest(path=path), patch.object(smoke.subprocess, "check_output", return_value=rows), \
                    patch.object(smoke.embedded, "check_zero_bound_sockets") as check:
                self.assertEqual(smoke.embedded_tree(10, worker_path=path), expected)
                self.assertCountEqual([call.args[0] for call in check.call_args_list], [10, *expected])


class ThreadHistoryTests(unittest.TestCase):
    def test_live_deleted_and_disabled_scopes_have_distinct_history_contracts(self):
        source = smoke.source_thread({"kind": "readiness", "id": "gateway"}, "gateway-1")
        deleted = smoke.source_thread({"kind": "readiness", "id": "search"}, "search-1")
        general = smoke.GENERAL_THREAD
        disabled = False
        rejections = []

        def request(path, scope=None, *, expected=200):
            if path == "threads":
                return [] if disabled else [{"scope": source}, {"scope": general}]
            self.assertEqual(path, "thread_history")
            if scope == deleted or (disabled and scope == source):
                self.assertEqual(expected, 503 if disabled else 404)
                rejections.append(expected)
                return None
            self.assertEqual(expected, 200)
            if disabled:
                self.assertEqual(scope, general)
                return []
            return [{"turn_id": scope["kind"], "thread": scope, "reply": "Retained reply"}]

        smoke.verify_thread_history(request, source, deleted,
                                    {"source": [source["kind"]], "general": [general["kind"]]})
        disabled = True
        smoke.verify_disabled_threads(request, source)
        self.assertEqual(rejections, [404, 503])


class MissingPackTests(unittest.TestCase):
    def run_probe(self, *, effective=None, latest=None, threads=None, workers=None):
        unavailable = {"enabled": True, "phase": "unavailable", "availability_reason": "pack_missing",
                       "generator": {"phase": "unavailable", "reason": "pack_missing", "effective": effective},
                       "revision": 1}
        settings = iter([{"enabled": False, "phase": "off", "revision": 0}, unavailable,
                         unavailable, {}, {"enabled": False, "phase": "off"}])
        rejected = []

        def request(path, payload=None, *, expected=200):
            if path == "settings":
                return next(settings)
            if path == "turns":
                rejected.append((payload["request_id"], expected))
                return None
            return {"threads": threads or [], "latest": latest}[path]

        registration = {"registration_id": "fixture", "registration_revision": 1, "context_revision": 2}
        session = nullcontext((Mock(), registration, request))
        with tempfile.TemporaryDirectory() as root, patch.object(smoke, "embedded_qa_session", return_value=session), \
                patch.object(smoke, "embedded_tree", return_value=workers or []):
            context = smoke.verify_missing_pack(Path(__file__), Path(root) / "state", "marker")
        self.assertEqual(context, smoke.authorize(registration))
        self.assertEqual(rejected, [("offline-disabled", 503), ("offline-missing", 503)])

    def test_rejects_both_turns_and_returns_the_registration_for_reopen(self):
        self.run_probe()

    def test_never_accepts_a_fallback_worker_or_retained_context(self):
        for case in ({"effective": "fallback"}, {"workers": [123]}, {"latest": {"reply": "stale"}},
                     {"threads": ["attached"]}):
            with self.subTest(case=case), self.assertRaises(ValueError):
                self.run_probe(**case)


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
