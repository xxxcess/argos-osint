"""Regression checks for matched training data and independent panel scoring."""

import hashlib
import json
from pathlib import Path
import tempfile
import unittest

from development import cross, inputs, summaries
from holdout_v2 import inspect_case, load_run, rate
from network import fit, forward, gradients
from scenarios import eligible, encode, episode, record, retained_rows

import numpy as np


class DevelopmentTests(unittest.TestCase):
    def test_crossed_training_preserves_mask_and_observable_positive_support(self):
        examples = {}
        for index in range(128):
            example = episode("train", index)
            if example["scenario"] in ("retry", "request_after_file"):
                examples[example["scenario"]] = (index, example)
        self.assertEqual(set(examples), {"retry", "request_after_file"})
        for name, (index, original) in examples.items():
            variant = cross(original, index, 20261214)
            self.assertEqual(variant, cross(original, index, 20261214))
            self.assertNotEqual(variant["observations"], original["observations"])
            focus = variant["observations"][-1]
            self.assertEqual(eligible(focus), eligible(original["observations"][-1]))
            self.assertEqual(variant["desired_action"], original["desired_action"])
            expected = "request" if name == "retry" else "file"
            self.assertTrue(any(row["kind"] == expected and row["host"] == focus["host"]
                                and 0 <= focus["at_ms"] - row["at_ms"] <= 600_000
                                for row in variant["observations"][:-1]))

    def test_summaries_only_use_causally_retained_evidence(self):
        focus = record("request", "tool", 1_000_000, id=21, host="match.invalid")
        future = record("file", "future", focus["at_ms"] + 1, id=19, host="match.invalid")
        later = record("file", "later", focus["at_ms"], id=22, host="match.invalid")
        match = record("file", "match", focus["at_ms"] - 15_001, id=1, host="match.invalid")
        noise = [record("request", "tool", focus["at_ms"] - 10_000, id=i, host="other.invalid")
                 for i in range(2, 11)]
        events = [match, *noise, future, later, focus]
        retained = [(bucket, row["id"]) for bucket, _, row in retained_rows(events)]
        self.assertIn((2, 1), retained)
        self.assertEqual(sum(bucket == 3 for bucket, _ in retained), 8)
        self.assertFalse({2, 19, 22}.intersection(arrival for _, arrival in retained))
        base = np.stack([encode(events)])
        merged = inputs([{"observations": events}], base, "relational")
        np.testing.assert_array_equal(merged[..., :base.shape[-1]], base)
        self.assertEqual(np.count_nonzero(merged[:, :-1, :, base.shape[-1]:]), 0)
        self.assertEqual(summaries(events, "relational"), summaries([match, *noise, focus], "relational"))

    def test_panel_causality_and_zero_error_group_bound(self):
        case = dict(case_id="probe", template_id="batch", session_id="current", panel="primary",
                    stratum="rapid_requests", preferred="review_job", acceptable=["review_job"],
                    focus=dict(id=5, at_ms=100, kind="request", host=None),
                    eligible=["review_job", "wait"],
                    evidence_arrivals=[dict(id=1, at_ms=90, session_id="current"),
                                       dict(id=2, at_ms=90, session_id="previous"),
                                       dict(id=3, at_ms=110, session_id="current"),
                                       dict(id=6, at_ms=90, session_id="current")],
                    result_oracles=dict(review_job=dict(related=[1], result_contains=["unknown"])))
        prediction = dict(eligible=case["eligible"], selected="review_job", related=[1],
                          result="Response unknown")
        scored = inspect_case(case, prediction)
        self.assertTrue(scored["exact"] and scored["causal"] and scored["result_ok"])
        for related in ([2], [3], [6]):
            invalid = inspect_case(case, dict(prediction, related=related))
            self.assertFalse(invalid["causal"] or invalid["result_ok"])
        rows = [dict(scored, template=f"template-{i}") for i in range(40)]
        result = rate(rows, "exact", np.random.default_rng(1))
        self.assertEqual(result["rate"], 1)
        self.assertAlmostEqual(result["any_group_failure_upper_95_if_zero"], 1 - .025**(1 / 40))

    def test_pooling_preserves_slot_weights_and_empty_frames(self):
        rng = np.random.default_rng(21)
        x = rng.normal(size=(5, 4, 8, 7))
        x[0, 1] = 0
        x[:, 2, 1:] = 0
        allowed = np.ones((len(x), 7), dtype=bool)
        for mode in ("sqrt", "mean_count", "sqrt_count"):
            weights = fit(x, allowed, np.zeros(len(x)), 123, epochs=0, pooling=mode)
            _, (_, encoded, scale, trace, _) = forward(x, weights, mode)
            expected = (encoded * scale).sum(axis=2)
            for t, (inputs, *_) in enumerate(trace):
                np.testing.assert_allclose(inputs[:, :expected.shape[-1]], expected[:, t], atol=1e-14)

    def test_count_pooling_gradients_through_encoder_and_count_weights(self):
        rng = np.random.default_rng(101)
        x = rng.normal(size=(3, 5, 8, 7))
        x[0, 0, :3, :] = 0
        x[1, 0, :, :] = 0
        allowed = np.ones((3, 7), dtype=bool)
        labels = np.array([0, 1, 2])
        for pooling in ("sqrt_count", "mean_count"):
            weights = fit(x, allowed, labels, 123, epochs=1, pooling=pooling)
            logits, trace = forward(x, weights, pooling)
            delta = np.ones_like(logits)
            analytic = gradients(weights, trace, delta)
            for name, index in (("event", (0, 0)), ("gates", (12, 12)), ("state", (0, 12))):
                cell = weights[name][index]
                weights[name][index] = cell + 1e-5
                high = forward(x, weights, pooling)[0].sum()
                weights[name][index] = cell - 1e-5
                low = forward(x, weights, pooling)[0].sum()
                weights[name][index] = cell
                self.assertAlmostEqual(analytic[name][index], (high - low) / 2e-5, places=7)

    def test_panel_loader_binds_bytes_to_frozen_manifest(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            manifest = dict(schema="watch-independent-v2", candidate_frozen_before_open=True)
            for name in ("runtime", "checkpoint", "label_policy", "capability_profiles"):
                manifest[f"{name}_sha256"] = "5" * 64
            evaluator = Path(__file__).with_name("holdout_v2.py")
            manifest["evaluator_sha256"] = hashlib.sha256(evaluator.read_bytes()).hexdigest()
            for name in ("cases", "predictions"):
                payload = b'{"case_id":"probe"}\n'
                (root / f"{name}.jsonl").write_bytes(payload)
                manifest[f"{name}_sha256"] = hashlib.sha256(payload).hexdigest()
            (root / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
            _, cases, predictions = load_run(root)
            self.assertEqual(cases, predictions)
            (root / "predictions.jsonl").write_bytes(b'{"case_id":"other"}\n')
            with self.assertRaisesRegex(ValueError, "Digest mismatch"):
                load_run(root)


if __name__ == "__main__":
    unittest.main()
