"""Numerics and observation boundary checks. No workstation data or credentials."""

import hashlib
import json
import unittest

from train import MODEL, ROOT, SEED, build, predict
from network import fit, forward, gradients, probabilities
from scenarios import ACTIONS, FEATURES, SPLITS, eligible, encode, episode, record
import numpy as np


class WatchTests(unittest.TestCase):
    def test_manifest_and_isolation(self):
        report = json.loads((ROOT / "evaluation.json").read_text())
        checkpoint = (MODEL / "v1.json").read_bytes()
        self.assertEqual(hashlib.sha256(checkpoint).hexdigest(), report["model_sha256"])
        self.assertEqual(json.loads(checkpoint)["training_sha256"], report["splits"]["train"]["sha256"])
        previous, sources, families = 0, set(), set()
        for split in SPLITS:
            x, mask, targets, rows, receipt = build(split, None)
            self.assertEqual(receipt, report["splits"][split])
            self.assertGreater(receipt["first_ms"], previous)
            previous = receipt["last_ms"]
            names = {r["source"] for r in rows}
            self.assertTrue(names.isdisjoint(sources))
            sources.update(names)
            self.assertTrue(np.all(mask[np.arange(len(targets)), targets]))
            self.assertTrue(np.isfinite(x).all())
            if split == "holdout":
                self.assertTrue({r["scenario"] for r in rows[::2]}.isdisjoint(families))
            families.update(r["scenario"] for r in rows)

    def test_holdout_replays_frozen_weights(self):
        model = json.loads((MODEL / "v1.json").read_text())
        self.assertEqual(model["features"], list(FEATURES))
        self.assertEqual(model["actions"], list(ACTIONS))
        weights = {k: np.array(v) for k, v in model["weights"].items()}
        x, mask, targets, _, _ = build("holdout", None)
        logits, _ = forward(x, weights)
        decisions = predict(logits, mask, model["threshold"])
        self.assertTrue(np.all(mask[np.arange(len(targets)), decisions]))
        score = json.loads((ROOT / "evaluation.json").read_text())["holdout"]["nontrivial"]
        exact = np.sum((mask.sum(axis=1) > 1) & (decisions == targets))
        self.assertEqual(exact, score["watch"]["exact"])
        self.assertGreater(exact, score["focus_only"]["exact"])

    def test_ignores_future_and_post_decision_fields(self):
        event = record("request", "tool", 10000, host="test.invalid")
        future = record("file", "input.csv", 10001, host="test.invalid")
        enriched = dict(event, warning="test", reviewed=True, detail="private", decision={"id": 42})
        np.testing.assert_array_equal(encode([event]), encode([future, enriched]))
        self.assertFalse(np.array_equal(encode([event]), encode([dict(future, at_ms=9999), event])))

    def test_empty_optional_strings_equal_missing_in_features_and_eligibility(self):
        optional = {key: "" for key in ("host", "ip", "sha256", "app")}
        file = record("file", "synthetic.csv", 10000)
        request = record("request", "tool", 9999)
        empty = dict(file, **optional)
        omitted = {k: v for k, v in file.items() if k not in optional}
        self.assertEqual(eligible(empty), eligible(omitted))
        self.assertEqual([action for action, yes in zip(ACTIONS, eligible(empty)) if yes], ["wait"])
        np.testing.assert_array_equal(encode([request, omitted]), encode([dict(request, **optional), empty]))

    def test_each_layer_gradient(self):
        events = [episode("train", i)["observations"] for i in range(12)]
        x = np.stack([encode(e) for e in events])
        mask = np.array([eligible(e[-1]) for e in events])
        w = fit(x, mask, np.zeros(len(x)), SEED, epochs=0)
        # Differentiate a fixed scalar probe at the most responsive coefficient in each layer.
        delta = np.random.default_rng(SEED).normal(size=mask.shape)
        logits, cache = forward(x, w)
        self.assertTrue(np.all(probabilities(logits, mask)[~mask] == 0))
        for name, grad in gradients(w, cache, delta).items():
            idx = np.unravel_index(np.argmax(abs(grad)), grad.shape)
            self.assertGreater(abs(grad[idx]), 1e-6)
            initial = w[name][idx]
            values = []
            for shift in (1e-6, -1e-6):
                w[name][idx] = initial + shift
                values.append(np.sum(delta * forward(x, w)[0]))
            w[name][idx] = initial
            self.assertAlmostEqual((values[0] - values[1]) / 2e-6, grad[idx], places=6)

    def test_attn_count_each_layer_gradient(self):
        events = [episode("train", i)["observations"] for i in range(12)]
        x = np.stack([encode(e) for e in events])
        mask = np.array([eligible(e[-1]) for e in events])
        w = fit(x, mask, np.zeros(len(x), dtype=int), SEED, epochs=0, pooling="attn_count")
        self.assertIn("attn", w)
        delta = np.random.default_rng(SEED + 1).normal(size=mask.shape)
        logits, cache = forward(x, w, pooling="attn_count")
        self.assertTrue(np.all(probabilities(logits, mask)[~mask] == 0))
        for name, grad in gradients(w, cache, delta).items():
            idx = np.unravel_index(np.argmax(abs(grad)), grad.shape)
            self.assertGreater(abs(grad[idx]), 1e-6)
            initial = w[name][idx]
            values = []
            for shift in (1e-6, -1e-6):
                w[name][idx] = initial + shift
                values.append(np.sum(delta * forward(x, w, pooling="attn_count")[0]))
            w[name][idx] = initial
            self.assertAlmostEqual((values[0] - values[1]) / 2e-6, grad[idx], places=6)

    def test_label_smoothing_and_grad_clip_preserve_masking(self):
        events = [episode("train", i)["observations"] for i in range(16)]
        x = np.stack([encode(e) for e in events])
        mask = np.array([eligible(e[-1]) for e in events])
        labels = np.array([int(np.flatnonzero(row)[0]) for row in mask])
        w1 = fit(
            x, mask, labels, SEED, epochs=3, pooling="attn_count",
            weight_decay=1e-3, cosine_lr=True, label_smoothing=0.01, max_grad_norm=5.0,
        )
        w2 = fit(
            x, mask, labels, SEED, epochs=3, pooling="attn_count",
            weight_decay=1e-3, cosine_lr=True, label_smoothing=0.01, max_grad_norm=5.0,
        )
        for name in w1:
            self.assertTrue(np.all(np.isfinite(w1[name])))
            self.assertTrue(np.array_equal(w1[name], w2[name]))
        probs = probabilities(forward(x, w1, pooling="attn_count")[0], mask)
        self.assertTrue(np.all(probs[~mask] == 0))


if __name__ == "__main__":
    unittest.main()
