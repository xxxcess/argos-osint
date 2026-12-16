"""Check packaged Assistant performance reporting without model inference."""

from contextlib import contextmanager
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from threading import Barrier
from types import SimpleNamespace
import unittest
from unittest import mock

import fleetworks_assistant_performance as performance


class BundleVerificationTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.app = Path(temporary.name).resolve()
        self.binary = self.app / "bin/argos-api-host"
        self.binary.parent.mkdir(parents=True)
        self.binary.write_bytes(b"test companion")
        self.binary.chmod(0o700)
        self.target = "x86_64-unknown-linux-gnu"
        self.revision = "a" * 40
        self.relative = "share/fleetworks/resources/inbox-qa-pack"
        self.worker = f"{self.relative}/{performance.pack.WORKER}"
        self.pack_manifest = "b" * 64
        self.worker_digest = "c" * 64
        self.manifest = self.app / "share/fleetworks/fleetworks-manifest.json"
        self.manifest.parent.mkdir(parents=True)
        self.inventory = {
            "target": self.target, "revision": self.revision, "dirty": False,
            "files": {
                "bin/argos-api-host": performance.pack.sha256(self.binary),
                self.worker: self.worker_digest,
                f"{self.relative}/{performance.pack.MANIFEST}": self.pack_manifest,
            },
            "inbox_qa_pack": {"relative_path": self.relative, "model_target": performance.MODEL,
                              "manifest_sha256": self.pack_manifest},
        }
        self.verified_pack = {"files": {performance.pack.WORKER: self.worker_digest},
                              "model_revision": performance.pack.GENERATOR_REVISION}
        for attribute, value in (("system", "Linux"), ("machine", "x86_64")):
            patch = mock.patch.object(performance.platform, attribute, return_value=value)
            patch.start()
            self.addCleanup(patch.stop)

    def write_manifest(self):
        self.manifest.write_text(json.dumps(self.inventory), encoding="utf-8")
        return SimpleNamespace(app=self.app, revision=self.revision,
                               app_manifest_sha256=performance.pack.sha256(self.manifest))

    def test_benchmark_uses_the_pack_declared_by_the_verified_app(self):
        args = self.write_manifest()
        with mock.patch.object(performance.pack, "verify_directory", return_value=self.verified_pack) as verify:
            binary, worker, identity = performance.verify_bundle(args)
        self.assertEqual(binary, self.binary)
        self.assertEqual(worker, self.app / self.worker)
        self.assertEqual(identity["worker_sha256"], self.worker_digest)
        self.assertEqual(identity["pack_manifest_sha256"], self.pack_manifest)
        verify.assert_called_once_with(self.app / self.relative, self.target, self.pack_manifest)

    def test_changed_manifest_is_rejected_before_verifying_pack(self):
        args = self.write_manifest()
        self.inventory["revision"] = "d" * 40
        self.write_manifest()
        with mock.patch.object(performance.pack, "verify_directory") as verify:
            with self.assertRaisesRegex(ValueError, "manifest SHA-256"):
                performance.verify_bundle(args)
        verify.assert_not_called()

    def test_separately_verified_pack_must_match_candidate_worker_pin(self):
        self.inventory["files"][self.worker] = "d" * 64
        args = self.write_manifest()
        with mock.patch.object(performance.pack, "verify_directory", return_value=self.verified_pack):
            with self.assertRaisesRegex(ValueError, "pinned worker"):
                performance.verify_bundle(args)


class MeasurementTests(unittest.TestCase):
    def test_cold_activation_uses_fresh_default_and_timed_ipc_settings(self):
        before = {"enabled": False, "phase": "off", "revision": 3,
                  "generator": {"preference": "gpt2_small"}}
        ready = {"phase": "ready", "generator": {"effective": performance.MODEL}}
        request = mock.Mock(side_effect=[before, {"phase": "starting"}, ready])
        with mock.patch.object(performance.time, "monotonic", side_effect=[1.0, 1.1, 1.2, 1.5]):
            observed, elapsed = performance.activate(request, {"workstation": "fixture"})
        self.assertEqual(observed, ready)
        self.assertEqual(elapsed, 500)
        self.assertEqual(request.call_args_list, [
            mock.call("settings"),
            mock.call("settings", {"context": {"workstation": "fixture"}, "expected_revision": 3, "enabled": True}),
            mock.call("settings"),
        ])

    def test_p95_includes_only_verified_runtime_route_and_retains_failure_counts(self):
        args = (mock.Mock(), {}, "case")
        timings = {"terminal_ms": 10, "first_answer_text_ms": 7}
        verified = {"state": "answered", "reply": "Hello", "model_target": performance.MODEL,
                    "thinking_trace": {"text": "Reply", "output_tokens": 3}, "writing_output_tokens": 1,
                    "context": {"model_windows": 2}}
        rows = []
        for turn, admitted in ((verified, True), ({**verified, "model_target": "other"}, True),
                               ({**verified, "state": "failed"}, True), (verified, False),
                               ({**verified, "writing_output_tokens": None}, True)):
            with mock.patch.object(performance.bench, "read_turn", return_value=(turn, timings, admitted)):
                row, _ = performance.measure_turn(*args)
                rows.append(row)
        self.assertEqual(performance.summarize(rows), {
            "submitted": 5, "generated_by_default": 1, "states": {"answered": 4, "failed": 1},
            "p95_terminal_ms": 10, "p95_first_answer_text_ms": 7,
        })
        self.assertIsNone(performance.summarize(rows[1:])["p95_terminal_ms"])

    def test_missing_pack_uses_isolated_copy_and_records_actual_rejections(self):
        calls = []

        def request(path, payload=None, *, expected=None):
            calls.append((path, payload, expected))
            return [] if path == "threads" else None

        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / "verified"
            binary.write_bytes(b"candidate binary")
            digest = performance.pack.sha256(binary)

            @contextmanager
            def launch(standalone):
                self.assertNotEqual(standalone, binary)
                self.assertEqual(performance.pack.sha256(standalone), digest)
                yield SimpleNamespace(proc=SimpleNamespace(pid=42)), {}, request

            settled = {"phase": "unavailable", "availability_reason": "pack_missing",
                       "generator": {"effective": None}}
            with (mock.patch.object(performance, "fresh_companion", side_effect=launch),
                  mock.patch.object(performance.qa, "authorize", return_value={}),
                  mock.patch.object(performance, "activate", return_value=(settled, 15)),
                  mock.patch.object(performance.qa, "embedded_tree", return_value=[]),
                  mock.patch.object(performance, "rss_sample", return_value={"companion": 1000}),
                  mock.patch.object(performance.bench, "process_high_water_rss_bytes", return_value=2000)):
                report = performance.measure_missing_pack(binary, digest, None, 2)
        self.assertEqual(calls, [
            ("turns", {"request_id": f"performance-missing-{index}", "context": {},
                       "question": performance.QUESTION}, 503) for index in range(2)
        ] + [("latest", None, None), ("threads", None, None)])
        self.assertEqual(report["activation_until_unavailable_ms"], 15)
        self.assertEqual(report["rejection_status"], 503)
        self.assertEqual(len(report["rejection_ms"]), 2)

    def test_request_overlap_excludes_disjoint_and_adjacent_intervals(self):
        self.assertEqual(performance.turn_overlap_ms([(0, 2), (1, 3)]), 1000)
        self.assertEqual(performance.turn_overlap_ms([(0, 1), (1, 2)]), 0)
        self.assertEqual(performance.turn_overlap_ms([(0, 1), (2, 3)]), 0)

    def test_concurrent_phase_overlaps_warm_requests_from_two_verified_companions(self):
        sessions = iter((10, 20))
        rendezvous = Barrier(2)
        requests = []

        @contextmanager
        def launch(_):
            pid = next(sessions)
            session = SimpleNamespace(proc=SimpleNamespace(pid=pid), transport_attestation={})
            yield session, {"pid": pid}, None

        def read_turn(_request, context, case, _question):
            if not case.startswith("warmup-"):
                requests.append(context["pid"])
                rendezvous.wait(timeout=3)
            return {"state": "answered", "model_target": performance.MODEL, "reply": "Ready",
                    "thinking_trace": {"text": "Reply", "output_tokens": 3}, "writing_output_tokens": 1,
                    "context": {"model_windows": 1}}, {"terminal_ms": 1, "first_answer_text_ms": 1}, True

        ready = {"phase": "ready", "generator": {"effective": performance.MODEL}}
        with (mock.patch.object(performance, "fresh_companion", side_effect=launch),
              mock.patch.object(performance.qa, "authorize", side_effect=lambda context: context),
              mock.patch.object(performance, "activate", return_value=(ready, 15)),
              mock.patch.object(performance.qa, "embedded_tree",
                                side_effect=lambda pid, worker_path=None: [pid + 1] if worker_path else []),
              mock.patch.object(performance.bench, "read_turn", side_effect=read_turn),
              mock.patch.object(performance, "rss_sample", return_value={"worker": 500, "companion": 1000}),
              mock.patch.object(performance.bench, "process_high_water_rss_bytes", return_value=2000),
              mock.patch.object(performance, "verify_affinity") as affinity):
            phase = performance.measure_phase(Path("/companion"), Path("/bundled/worker"), {2}, 1, 2)
        self.assertCountEqual(requests, [10, 20])
        self.assertEqual(phase["summary"]["generated_by_default"], 2)
        self.assertGreater(phase["paired_request_overlap_ms"][0], 0)
        self.assertTrue(all(call.args[0] == {2} for call in affinity.call_args_list))

    @unittest.skipUnless(sys.platform == "linux", "Linux scheduler affinity check")
    def test_child_inherits_fixed_affinity_and_harness_restores_it_after_failure(self):
        original = os.sched_getaffinity(0)
        selected = {min(original)}
        with self.assertRaisesRegex(RuntimeError, "restore affinity"):
            with performance.cpu_budget(selected):
                output = subprocess.check_output(
                    [sys.executable, "-B", "-c", "import os; print(sorted(os.sched_getaffinity(0)))"],
                    text=True, timeout=5,
                )
                self.assertEqual(json.loads(output), sorted(selected))
                raise RuntimeError("restore affinity")
        self.assertEqual(os.sched_getaffinity(0), original)


if __name__ == "__main__":
    unittest.main()
