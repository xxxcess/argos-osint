"""Unit and stress tests for Vigil's bounded past-only summary."""

import math
import unittest

from challenge import panel, retention_visibility_audit
from development import inputs, summaries
from scenarios import encode, record
from summary import (
    HISTORY_BYTES,
    retained_bytes,
    MAX_FILE_HOSTS,
    MAX_JOB_HOSTS,
    RETENTION_WINDOW_MS,
    SUMMARY_SCHEMA,
    SUMMARY_VERSION,
    BoundedPastSummary,
    bounded_summary_features,
)

import numpy as np


class BoundedSummaryTests(unittest.TestCase):
    def test_versioning_expiration_scope_clearing_and_memory_bounds(self):
        state = BoundedPastSummary(scope_id="workstation-a", epoch=1)
        self.assertEqual(state.version, SUMMARY_VERSION)
        self.assertTrue(state.is_empty())

        base_ms = 10_000_000
        for i in range(1, 201):
            state.observe(
                record("file", f"staged/{i}.csv", base_ms + i * 100, id=i, host=f"file-{i}.invalid")
            )
            state.observe(
                record(
                    "request",
                    "sync",
                    base_ms + i * 100,
                    id=200 + i,
                    host=f"req-{i}.invalid",
                    job_id=f"job-{i % 7}",
                )
            )
        focus = record(
            "request", "sync", base_ms + 30_000, id=500, host="file-200.invalid", job_id="job-1"
        )
        _, meta = state.features_for(focus)
        self.assertEqual(meta["schema"], SUMMARY_SCHEMA)
        self.assertEqual(meta["version"], SUMMARY_VERSION)
        self.assertLessEqual(meta["active_file_hosts"], MAX_FILE_HOSTS)
        self.assertLessEqual(meta["active_job_hosts"], MAX_JOB_HOSTS)
        self.assertGreater(meta["evicted_keys"], 0)
        self.assertTrue(meta["has_matching_host_link"])

        state.expire(base_ms + RETENTION_WINDOW_MS + 50_000)
        self.assertTrue(state.is_empty())

        state.observe(record("file", "fresh.csv", base_ms + RETENTION_WINDOW_MS + 60_000, id=501, host="fresh.invalid"))
        self.assertEqual(len(state), 1)
        self.assertFalse(state.reconcile_version(SUMMARY_VERSION + 1))
        self.assertTrue(state.is_empty())

        state.observe(record("file", "fresh.csv", base_ms + RETENTION_WINDOW_MS + 61_000, id=502, host="fresh.invalid"))
        self.assertFalse(state.set_scope("workstation-a", 1))
        self.assertEqual(len(state), 1)
        self.assertTrue(state.set_scope("workstation-a", 2))
        self.assertTrue(state.is_empty())

        state.observe(record("file", "fresh.csv", base_ms + RETENTION_WINDOW_MS + 62_000, id=503, host="fresh.invalid"))
        self.assertTrue(state.set_scope("workstation-b", 2))
        self.assertTrue(state.is_empty())

    def test_byte_bound_under_saturated_records_and_long_keys(self):
        for width in (32, 512, 5000):
            state = BoundedPastSummary()
            for cycle in range(16):
                for i in range(16):
                    state.observe(record("file", "path", cycle * 100 + i,
                                         id=cycle * 48 + i + 1,
                                         host=f"file-{i}-" + "x" * width))
                    self.assertLessEqual(retained_bytes(state), HISTORY_BYTES)
                for i in range(32):
                    state.observe(record("request", f"tool-{i}-" + "t" * width,
                                         cycle * 100 + 16 + i, id=cycle * 48 + i + 17,
                                         host=f"host-{i}-" + "h" * width,
                                         job_id=f"job-{i}-" + "j" * width))
                    self.assertLessEqual(retained_bytes(state), HISTORY_BYTES)
            if width == 32:
                self.assertEqual(len(state.file_hosts), 16)
                self.assertEqual(len(state.job_hosts), 32)
                self.assertEqual(state.evicted_keys, 0)
            else:
                self.assertGreater(state.evicted_keys, 0)
            state.expire(RETENTION_WINDOW_MS + 2000)
            self.assertTrue(state.is_empty())
            self.assertLessEqual(retained_bytes(state), HISTORY_BYTES)

    def test_strictly_excludes_future_events_and_isolates_job_attribution(self):
        focus = record("request", "sync", 2_000_000, id=20, host="target.invalid", job_id="job-alpha")
        events = [
            record("file", "future.csv", focus["at_ms"] + 1, id=10, host="target.invalid"),
            record("file", "later.csv", focus["at_ms"] - 1000, id=21, host="target.invalid"),
            record("request", "sync", focus["at_ms"] - 2000, id=11, host="target.invalid", job_id="job-beta"),
            record("request", "sync", focus["at_ms"] - 3000, id=12, host="target.invalid"),
            record("gap", "TCP snapshots", focus["at_ms"] - 4000, id=13),
            record("gap", "Future gap", focus["at_ms"] + 500, id=14),
            focus,
        ]
        summary = BoundedPastSummary.from_history(events, scope_id="workstation-a", epoch=1)
        feats, meta = summary.features_for(focus)
        self.assertFalse(meta["has_matching_host_link"])
        self.assertFalse(meta["has_same_job_retry"])
        self.assertEqual(meta["observed_gaps"], 1)
        self.assertEqual(feats[0], 0.0)
        self.assertEqual(feats[4], 0.0)
        self.assertGreater(feats[7], 0.0)

    def test_formula_parity_with_native_rust_vector(self):
        focus = record("request", "sync", 9_000_000, id=50, host="relay.invalid", job_id="job-1")
        events = []
        for i in range(1, 7):
            events.append(
                record("request", "sync", focus["at_ms"] - i * 2000, id=i * 2, host="relay.invalid", job_id="job-1")
            )
            events.append(
                record("request", "sync", focus["at_ms"] - i * 2000 + 500, id=i * 2 + 1, host="relay.invalid", job_id="job-2")
            )
        events.append(
            record("request", "sync", focus["at_ms"] - 30_000, id=20, host="other.invalid", job_id="job-1")
        )
        events.append(focus)

        feats = bounded_summary_features(events, scope_id="workstation-a", epoch=1)
        expected_count_6 = math.log2(7.0) / math.log2(33.0)
        expected_min_age = math.log2(3.0) / 12.0
        expected_spacing = math.log2(3.0) / 12.0
        expected_other_1 = math.log2(2.0) / math.log2(33.0)
        self.assertAlmostEqual(feats[0], expected_count_6, places=6)
        self.assertAlmostEqual(feats[1], expected_count_6, places=6)
        self.assertAlmostEqual(feats[2], expected_min_age, places=6)
        self.assertAlmostEqual(feats[3], expected_spacing, places=6)
        self.assertAlmostEqual(feats[6], expected_other_1, places=6)

        base = np.stack([encode(events)])
        merged = inputs([{"observations": events}], base, "bounded_summary")
        np.testing.assert_allclose(merged[0, -1, 0, -8:], feats)
        self.assertEqual(summaries(events, "bounded_summary"), feats)

    def test_challenge_retention_chronology_omitted_links_reduced_below_target(self):
        audit = retention_visibility_audit(panel())
        self.assertEqual(audit["positive_total"], 200)
        self.assertEqual(audit["negative_total"], 200)
        self.assertEqual(audit["raw_omitted"], 125)
        self.assertLessEqual(audit["summary_omitted"], 20)
        self.assertEqual(audit["summary_omitted"], 0)
        self.assertEqual(audit["summary_false_links"], 0)


if __name__ == "__main__":
    unittest.main()
