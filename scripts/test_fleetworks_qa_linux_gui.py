"""Offline unit tests for the Linux X11 GUI harness."""

import contextlib
import io
import json
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

import fleetworks_qa_ipc_observer as observer
import fleetworks_qa_linux_gui as linux_gui
import fleetworks_qa_smoke as smoke


class JournalReaderTests(unittest.TestCase):
    def test_only_complete_new_lines_are_decoded_and_previous_polls_stay_stable(self):
        with tempfile.TemporaryDirectory() as directory:
            journal = Path(directory) / "journal.jsonl"
            read = linux_gui.journal_reader(journal)
            journal.write_text('{"cursor":1}\n{"cursor":')
            with mock.patch.object(json, "loads", wraps=json.loads) as decode:
                first = read()
                self.assertEqual(read(), [{"cursor": 1}])
                with journal.open("a") as stream:
                    stream.write('2}\n')
                self.assertEqual(read(), [{"cursor": 1}, {"cursor": 2}])
                self.assertEqual(first, [{"cursor": 1}])
                self.assertEqual(decode.call_count, 2)

    def test_rewrite_truncate_and_malformed_append_cannot_reuse_stale_evidence(self):
        with tempfile.TemporaryDirectory() as directory:
            journal = Path(directory) / "journal.jsonl"
            read = linux_gui.journal_reader(journal)
            for cursor in (1, 2):
                journal.write_text(json.dumps({"cursor": cursor}) + "\n")
                self.assertEqual(read(), [{"cursor": cursor}])
            journal.write_text("")
            self.assertEqual(read(), [])
            journal.write_text('{"cursor":3}\nbad\n')
            with self.assertRaises(json.JSONDecodeError):
                read()
            journal.write_text('{"cursor":3}\n')
            self.assertEqual(read(), [{"cursor": 3}])


class HealthNavigationTests(unittest.TestCase):
    def test_gateway_search_reverses_at_boundaries_and_stops_on_the_check(self):
        previous = "workstation-health-previous"
        following = "workstation-health-next"
        gateway = "readiness-trigger-gateway"
        self.assertEqual(linux_gui.gateway_step({previous}, "next"), previous)
        self.assertEqual(linux_gui.gateway_step({following}, "previous"), following)
        self.assertEqual(linux_gui.gateway_step({following, previous}, "previous"), previous)
        self.assertEqual(linux_gui.gateway_step({following, gateway}, "next"), gateway)
        self.assertIsNone(linux_gui.gateway_step(set(), "next"))


class QaLinuxGuiMemoryTests(unittest.TestCase):
    def test_memory_reading_is_specific_to_the_observed_thread(self):
        self.assertEqual(linux_gui.host_utilization_text("API host memory usage", 133),
                         "The API host memory usage is 13.3%.")
        self.assertEqual(smoke.host_pressure_texts("API host memory usage", 133),
                         {"The API host memory usage is 13.3% (normal pressure)."})
        self.assertEqual(linux_gui.host_utilization_text("API host memory usage", 950),
                         "The API host memory usage is 95.0%.")


class QaLinuxGuiCancellationTimingTests(unittest.TestCase):
    def test_measures_from_click_through_visible_observation(self):
        calls = mock.Mock()
        calls.clock.side_effect = [10_000_000_000, 10_250_000_000, 11_975_000_000]
        app, canceled_view = object(), mock.Mock()
        with (mock.patch.object(linux_gui.subprocess, "run", calls.xdotool),
              mock.patch.object(linux_gui.time, "monotonic_ns", calls.clock),
              mock.patch.object(linux_gui, "wait_for", calls.wait)):
            elapsed = linux_gui.measure_visible_cancellation((10, 20, 24, 36), canceled_view, app)
        self.assertEqual(elapsed, 1975.0)
        self.assertEqual(calls.mock_calls, [
            mock.call.xdotool(["xdotool", "mousemove", "22", "38"], check=True, timeout=5),
            mock.call.clock(),
            mock.call.xdotool(["xdotool", "click", "--delay", "0", "1"], check=True, timeout=2),
            mock.call.clock(),
            mock.call.wait(canceled_view, app, "the visible Sources panel with Stop removed",
                           timeout=1.75, interval=0.03, retry_stale_node=True),
            mock.call.clock(),
        ])

    def test_observation_must_finish_within_the_exact_limit(self):
        limit_ns = 2_000_000_000
        for elapsed_ns in (limit_ns, limit_ns + 1):
            with (self.subTest(elapsed_ns=elapsed_ns),
                  mock.patch.object(linux_gui.subprocess, "run"),
                  mock.patch.object(linux_gui.time, "monotonic_ns", side_effect=[0, 1, elapsed_ns]),
                  mock.patch.object(linux_gui, "wait_for", return_value=True)):
                if elapsed_ns == limit_ns:
                    self.assertEqual(linux_gui.measure_visible_cancellation((0, 0, 10, 10), None, None), 2000.0)
                else:
                    with self.assertRaisesRegex(AssertionError, "exceeding 2000 ms"):
                        linux_gui.measure_visible_cancellation((0, 0, 10, 10), None, None)

    def test_timing_out_without_visible_cancellation_fails(self):
        with (mock.patch.object(linux_gui.subprocess, "run"),
              mock.patch.object(linux_gui.time, "monotonic_ns", side_effect=[0, 600_000_000]),
              mock.patch.object(linux_gui, "wait_for", side_effect=TimeoutError)):
            with self.assertRaisesRegex(AssertionError, "not observed within 2000 ms"):
                linux_gui.measure_visible_cancellation((0, 0, 10, 10), None, None)


class QaLinuxGuiDiagnosticsTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name).resolve()

    def test_stage_extraction_retains_qa_stages_and_omits_raw_prose_and_secrets(self):
        secret_token = "fw-secret-bearer-999999"
        user_prose = "Confidential operator prose about Harbor Council payroll"
        raw_logs = "\n".join([
            f"\x1b[33mWARN\x1b[0m argos_api_host::qa_worker: qa_warm_stage=\"sandbox_setup\" qa_warm_elapsed_ms=412 Authorization=\"Bearer {secret_token}\" {user_prose}",
            f"INFO argos_api_host::inbox_qa_service: qa_replica_stage=\"ready\" note=\"{user_prose}\"",
            f"WARN argos_api_host::inbox_qa_service: qa_turn_stage=\"writing_deadline\" worker_exit_code=Some(137) prompt=\"{user_prose}\"",
            f"ERROR argos_api_host::local_ipc: token={secret_token} unrelated raw failure",
        ])

        summary = linux_gui.extract_sanitized_stages(raw_logs)
        serialized = json.dumps(summary)

        self.assertEqual(summary["diagnostic_log_lines"], 4)
        self.assertEqual(
            summary["qa_failure_stages"],
            [
                {"stage": "qa_replica_stage", "code": "ready"},
                {"stage": "qa_turn_stage", "code": "writing_deadline", "worker_exit_code": "Some(137)"},
                {"stage": "qa_warm_stage", "code": "sandbox_setup", "qa_warm_elapsed_ms": "412"},
            ],
        )
        self.assertNotIn(secret_token, serialized)
        self.assertNotIn("Confidential", serialized)
        self.assertNotIn("Harbor Council", serialized)
        self.assertNotIn("\x1b", serialized)

    def test_retain_stage_diagnostics_writes_json_artifact_and_prints_to_stderr(self):
        companion_log = self.root / "companion.log"
        desktop_log = self.root / "desktop.log"
        output = self.root / "evidence"
        output.mkdir()

        companion_log.write_text(
            "WARN argos_api_host: qa_turn_stage=thinking_deadline secret=top-secret-123\n"
            "INFO argos_api_host: qa_replica_stage=warm_timeout\n",
            encoding="utf-8",
        )
        desktop_log.write_text(
            "WARN fleetworks_desktop: qa_warm_stage=worker_startup_panic worker_panic_source=model_load\n",
            encoding="utf-8",
        )

        captured = io.StringIO()
        with contextlib.redirect_stderr(captured):
            summary = linux_gui.retain_stage_diagnostics(
                [self.root / "missing.prev", companion_log, desktop_log],
                output,
            )

        artifact = output / "failed-qa-stages.json"
        self.assertTrue(artifact.is_file())
        written = json.loads(artifact.read_text(encoding="utf-8"))
        printed = json.loads(captured.getvalue().strip())
        self.assertEqual(written, summary)
        self.assertEqual(printed, summary)
        stages = {(row["stage"], row["code"]) for row in written["qa_failure_stages"]}
        self.assertEqual(
            stages,
            {
                ("qa_replica_stage", "warm_timeout"),
                ("qa_turn_stage", "thinking_deadline"),
                ("qa_warm_stage", "worker_startup_panic"),
            },
        )
        self.assertNotIn("top-secret-123", artifact.read_text(encoding="utf-8"))

    def test_read_tail_text_bounds_large_logs_and_preserves_trailing_stages(self):
        log_path = self.root / "huge.log"
        early = "INFO early: qa_warm_stage=should_be_dropped_by_tail_bound\n"
        filler = ("INFO noise: " + ("x" * 120) + "\n") * 50
        trailing = "WARN late: qa_turn_stage=publication_timeout\n"
        log_path.write_text(early + filler + trailing, encoding="utf-8")

        tail = linux_gui.read_tail_text(log_path, max_bytes=512)
        self.assertLessEqual(len(tail.encode("utf-8")), 512)
        summary = linux_gui.extract_sanitized_stages(tail)
        self.assertEqual(
            summary["qa_failure_stages"],
            [{"stage": "qa_turn_stage", "code": "publication_timeout"}],
        )

    def test_observer_drains_large_companion_stderr_without_deadlock_and_bounds_segments(self):
        log_path = self.root / "companion-stderr.log"
        noisy = self.root / "noisy-stderr.py"
        noisy.write_text(
            f"""#!{sys.executable}
import sys
for index in range(600):
    sys.stderr.write(f"INFO noisy line {{index:04d}} " + ("y" * 180) + "\\n")
sys.stderr.write("WARN final: qa_turn_stage=writing_deadline qa_warm_elapsed_ms=91\\n")
sys.stderr.flush()
""",
            encoding="utf-8",
        )
        noisy.chmod(stat.S_IRWXU)

        proc = subprocess.Popen([str(noisy)], stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        try:
            with contextlib.redirect_stderr(io.StringIO()):
                observer.drain_companion_stderr(proc.stderr, log_path, max_segment_bytes=32 * 1024)
            self.assertEqual(proc.wait(timeout=10), 0)
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()

        prev_path = log_path.with_suffix(".prev")
        self.assertTrue(prev_path.is_file())
        self.assertLessEqual(prev_path.stat().st_size, 32 * 1024)
        self.assertLessEqual(log_path.stat().st_size, 32 * 1024)

        output = self.root / "out"
        output.mkdir()
        with contextlib.redirect_stderr(io.StringIO()):
            summary = linux_gui.retain_stage_diagnostics([prev_path, log_path], output)
        self.assertEqual(
            summary["qa_failure_stages"],
            [{"stage": "qa_turn_stage", "code": "writing_deadline", "qa_warm_elapsed_ms": "91"}],
        )

    def test_observer_cli_parser_and_companion_proxy_wire_stderr_log(self):
        stderr_log, legacy_inbox, companion, journal, rest = observer.parse_cli_args(
            ["--legacy-inbox", "--stderr-log", "/tmp/err.log",
             "/bin/companion", "/tmp/journal.jsonl", "--ipc-fd", "5"]
        )
        self.assertEqual(stderr_log, Path("/tmp/err.log"))
        self.assertTrue(legacy_inbox)
        self.assertEqual(companion, "/bin/companion")
        self.assertEqual(journal, Path("/tmp/journal.jsonl"))
        self.assertEqual(rest, ["--ipc-fd", "5"])

        legacy_stderr, legacy_inbox, legacy_companion, legacy_journal, legacy_rest = observer.parse_cli_args(
            ["/bin/companion", "/tmp/journal.jsonl", "--ipc-fd", "5"]
        )
        self.assertIsNone(legacy_stderr)
        self.assertFalse(legacy_inbox)
        self.assertEqual(legacy_companion, "/bin/companion")
        self.assertEqual(legacy_journal, Path("/tmp/journal.jsonl"))
        self.assertEqual(legacy_rest, ["--ipc-fd", "5"])

        app_dir = self.root / "Fleetworks-linux-x86_64"
        companion_bin = app_dir / "bin/argos-api-host"
        companion_bin.parent.mkdir(parents=True)
        companion_bin.write_bytes(b"#!/bin/sh\n")
        companion_bin.chmod(0o755)
        proxy, journal_path, companion_stderr = linux_gui.companion_proxy(self.root, app_dir)
        proxy_text = proxy.read_text(encoding="utf-8")
        self.assertIn("--stderr-log", proxy_text)
        self.assertIn(str(companion_stderr), proxy_text)
        self.assertEqual(journal_path, self.root / "qa-ipc-journal.jsonl")

    def test_observer_projects_only_two_legacy_settings_flags(self):
        settings = {
            "supports_guided_inbox": True, "supports_threads": True,
            "supports_next_routes": True, "supports_thread_deletion": True,
            "phase": "ready", "generation": 5, "model_target": "gpt2-small",
        }
        expected_capability = {
            "op": "qa_settings_capabilities",
            "supports_guided_inbox": True, "supports_threads": True,
        }
        for operation in ("qa_settings", "qa_settings_update"):
            with self.subTest(operation=operation):
                frame = {
                    "frame": "response",
                    "body": {"request_id": 42, "outcome": {
                        "outcome": "ok", "data": {"payload": "json", "value": dict(settings)},
                    }},
                }
                raw = observer.encode_frame(frame)
                forwarded, actual = observer.settings_response(raw, frame, operation, legacy_inbox=False)
                self.assertEqual(forwarded, raw)
                self.assertEqual(actual, expected_capability)
                projected, actual = observer.settings_response(raw, frame, operation, legacy_inbox=True)
                self.assertEqual(actual, expected_capability)
                _, decoded = observer.read_wire_frame(io.BytesIO(projected))
                self.assertEqual(decoded["body"]["request_id"], 42)
                self.assertEqual(decoded["body"]["outcome"]["data"]["value"], {
                    **settings, "supports_guided_inbox": False, "supports_threads": False,
                })

    def test_observer_passes_unmatched_and_failed_settings_replies_byte_for_byte(self):
        for operation, outcome in [
            (None, {"outcome": "ok", "data": {"payload": "json", "value": {}}}),
            ("qa_events", {"outcome": "ok", "data": {"payload": "json", "value": {}}}),
            ("qa_settings", {"outcome": "err", "data": {"status": 403, "code": "forbidden"}}),
            ("qa_settings_update", {"outcome": "ok", "data": {"payload": "empty"}}),
            ("qa_settings_update", {"outcome": "ok", "data": {"payload": "json", "value": []}}),
        ]:
            with self.subTest(operation=operation, outcome=outcome):
                frame = {"frame": "response", "body": {"request_id": 42, "outcome": outcome}}
                raw = observer.encode_frame(frame)
                self.assertEqual(
                    observer.settings_response(raw, frame, operation, legacy_inbox=True),
                    (raw, None),
                )


if __name__ == "__main__":
    unittest.main()
