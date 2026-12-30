"""Reproduce the shipped, no-override, Studio scorers on the committed v1 inputs."""

import gzip
import hashlib
import json
import time
from pathlib import Path

import numpy as np

from readiness import fixture_support

SHA = "37a7986c5201723a6381448e1f31cdb834a746dc"
ROOT = Path(__file__).resolve().parent
LENSES = ("change_investigation", "entity_link_review", "model_readiness")
PATHS = {"complete": "analysis-deep-sets.json", "sampled": "analysis-sampled.json"}
HASHES = {
    "analysis-deep-sets.json": "f3be41232fe6bf037c1221b73b8e7a87edd1334e2bad1296416c01df435f8a34",
    "analysis-sampled.json": "9f1e3034f6f02fe3ac56e61e211710e08208b58b334fd516b236cce3c3e3fe12",
    "complete.jsonl.gz": "5461b28599fb01b336fb09f763e00a499b0a758ee900836e09e7ad4fd352fcb5",
    "sampled.jsonl.gz": "3ab5664b59cdf55f642c1945b546b7963c861857543aa3f944b0f8cc8dfc9454",
}


def read(name):
    path = ROOT / "inputs" / name
    if not path.exists():
        base = ROOT.parents[1]
        path = (
            base
            / (
                "services/api-host/models/students"
                if name.endswith("json")
                else "tools/dataset-scenarios/release"
            )
            / name
        )
    data = path.read_bytes()
    if hashlib.sha256(data).hexdigest() != HASHES[name]:
        raise ValueError("Input does not match pinned release: " + name)
    return data


def load_panel(panel):
    model = json.loads(read(PATHS[panel]))
    lines = gzip.decompress(read(panel + ".jsonl.gz")).splitlines(keepends=True)
    rows = [json.loads(line) for line in lines]
    if panel == "complete":
        variants = {case["variant"] for case in rows if case["split"] == "train"}
        old = b"".join(
            line for line, case in zip(lines, rows) if case["variant"] in variants
        )
        assert hashlib.sha256(old).hexdigest() == model["provenance"]["fixtures_sha256"]
    else:
        assert hashlib.sha256(b"".join(lines)).hexdigest() == model["fixtures_sha256"]
    out = {}
    for split in ("train", "held_out"):
        preparation_ns = 0
        items = []
        answer = []
        ids = []
        truth = []
        cohorts = []
        groups = []
        for case in rows:
            if case["split"] != split:
                continue
            if panel == "complete":
                assert case["observations"][-1]["rows"] <= 256
                selected = case["observations"][-1]["candidate_sets"]
                key = case["fixture_id"]
                assert set(case["expected_lenses"]) == set(case["verified_lenses"])
                valid = set(case["expected_lenses"])
                cohort = "original" if case["variant"] in variants else "extension"
                allowed = [c for c in selected if c["eligible"]]
            else:
                assert case["rows"] > 256
                key = "sample-" + str(case["seed"])
                valid = {
                    e["input"]["fields"]["lens"]
                    for e in case["examples"]
                    if e["useful"]
                }
                cohort = "sampled"
                allowed = [e["input"] for e in case["examples"]]
                for e in allowed:
                    assert (
                        e["fields"]["eligible"]
                        and e["fields"]["pairs"]
                        and 0 < e["context"][0] < 1
                    )
            for t in allowed:
                if panel == "complete" and t["lens"] == "model_readiness":
                    # Adapter for this exact hash-verified fixture collection only.
                    # Real rows supply split_support directly. Never use the oracle receipts.
                    start = time.perf_counter_ns()
                    counts = fixture_support(case["observations"])
                    preparation_ns += time.perf_counter_ns() - start
                    t = {**t, "support": counts}
                items.append(t)
                answer.append(t.get("fields", t)["lens"] in valid)
                groups.append(len(ids))
            ids.append(key)
            cohorts.append(cohort)
            truth.append(valid)
        assert len(set(ids)) == len(ids)
        out[split] = {
            "items": items,
            "y": np.array(answer, dtype=int),
            "ids": ids,
            "truth": truth,
            "groups": np.array(groups),
            "cohorts": cohorts,
            "support_preparation_ms": preparation_ns / 1e6,
        }
    return model, out["train"], out["held_out"]


def packed(items):
    """Same bounded evidence for all methods. No fixture id, scenario family or label."""
    fields = [t.get("fields", t) for t in items]

    def stack(key, width):
        data = [t[key] for t in fields]
        sizes = np.array(list(map(len, data)))
        if np.any(sizes == 0) and key == "columns":
            raise ValueError("Missing columns")
        if sizes.min() == sizes.max() and sizes.min() > 0:
            return np.array(data, np.float32), sizes
        z = np.zeros((len(data), max(1, max(sizes)), width), np.float32)
        for k, row in enumerate(data):
            if row:
                z[k, : len(row)] = row
        return z, sizes

    lens = np.array([LENSES.index(t["lens"]) for t in fields])
    context = np.array([t.get("context", []) for t in items], np.float32)
    labels = np.eye(2 if context.shape[1] else 3, dtype=np.float32)[lens]
    return stack("columns", 12), stack("pairs", 4), np.hstack([context, labels]), lens


def features(batch):
    parts = []
    for x, n in batch[:2]:
        mask = np.arange(x.shape[1])[None, :] < n[:, None]
        parts.extend(
            [
                x.sum(1) / np.maximum(n[:, None], 1),
                np.where(
                    n[:, None] > 0, np.where(mask[:, :, None], x, np.inf).min(1), 0
                ),
                np.where(
                    n[:, None] > 0, np.where(mask[:, :, None], x, -np.inf).max(1), 0
                ),
            ]
        )
    return np.column_stack(parts + [batch[2]])


class Release:
    """CPU batch translation of Dense.output/pooled, with left-to-right f32 sums."""

    def __init__(self, model):
        self.w = {
            k: (
                np.array(model[k]["weights"], np.float32),
                np.array(model[k]["bias"], np.float32),
            )
            for k in ("columns", "pairs", "hidden", "scorer")
        }
        self.threshold = float(model.get("abstain_logit", model.get("threshold")))

    def layer(self, key, x):
        w, b = self.w[key]
        return np.maximum(
            0, np.cumsum(x[..., None, :] * w, axis=-1, dtype=np.float32)[..., -1] + b
        )

    def pool(self, key, part):
        x, n = part
        v = self.layer(key, x)
        mask = np.arange(x.shape[1])[None, :] < n[:, None]
        return np.cumsum(v * mask[:, :, None], axis=1, dtype=np.float32)[
            :, -1
        ] / np.maximum(n.astype(np.float32)[:, None], 1)

    def encode(self, batch):
        return np.column_stack(
            [self.pool("columns", batch[0]), self.pool("pairs", batch[1]), batch[2]]
        )

    def predict(self, enc):
        h = self.layer("hidden", enc)
        w, b = self.w["scorer"]
        effects = h * w[0]
        s = np.cumsum(effects, axis=1, dtype=np.float32)[:, -1] + b[0]
        return s, effects

    def parity(self, model):
        probes = []
        for a in model.get("parity_cases", []):
            # An empty pair set contributes exactly zero after pooling.
            for item, expected in zip(
                a["candidate_sets"], a["expected_logits"][1:], strict=True
            ):
                probes.append((item, expected))
        probes.extend((p["observation"], p["logit"]) for p in model.get("probes", []))
        out = []
        for item, target in probes:
            d = self.encode(packed([item]))
            out.append(abs(float(self.predict(d)[0][0]) - target))
        assert out and max(out) < 2e-4
        return {"probes": len(out), "max_error": max(out)}


def decide(scores, groups, n):
    # Sorted candidate order matches release tie handling.
    best = np.full(n, -1, dtype=int)
    for j, g in enumerate(groups):
        if best[g] < 0 or scores[j] > scores[best[g]]:
            best[g] = j
    return best


def metrics(rows):
    n = len(rows)
    tn, tp, fp, _miss = np.bincount([r["category"] for r in rows], minlength=4).tolist()
    available = sum(bool(r["truth"]) for r in rows)

    def pct(a, b):
        return 100 * a / b if b else 0.0

    return {
        "n": n,
        "available": available,
        "useful": tp,
        "unsupported": fp,
        "abstentions": tn,
        "missed": available - tp,
        "accuracy": pct(tn + tp, n),
        "precision": pct(tp, tp + fp),
        "recall": pct(tp, available),
        "f1": pct(2 * tp, available + tp + fp),
    }
