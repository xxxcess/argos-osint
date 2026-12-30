"""Fit one-sided sparse students to native logits. Supply bbk-trainer dataset-fixtures and sampled-fixtures JSONL."""
import hashlib
import json
from pathlib import Path
import sys

import numpy as np


def fit(path, name, keep):
    file = Path(__file__).resolve().parents[2] / "services/api-host/models" / f"analysis-{name}.json"
    model = json.loads(file.read_bytes())
    lenses = ["change_investigation", "entity_link_review", "model_readiness"]

    def layer(key, x):
        w = model[key]
        return np.maximum(0, np.asarray(x) @ np.asarray(w["weights"]).T + w["bias"])

    def terms(item):
        f = item.get("fields", item)
        inputs = []
        for key in ("columns", "pairs"):
            inputs.extend(layer(key, f[key]).mean(0) if f[key] else np.zeros(16))
        inputs.extend(item.get("context", []))
        inputs.extend([f["lens"] == lens for lens in lenses[:2 if "context" in item else 3]])
        return layer("hidden", inputs) * model["scorer"]["weights"][0]

    rows = {"train": [], "held_out": []}
    with open(path) as stream:
        for line in stream:
            case = json.loads(line)
            if case["split"] not in rows:
                continue
            items = ([v["input"] for v in case["examples"]] if "examples" in case else
                     [v for obs in case["observations"] for v in obs["candidate_sets"] if v["eligible"]])
            rows[case["split"]].extend(map(terms, items))
    train = np.asarray(rows["train"])
    # Greedily minimize squared teacher-logit error. Retain every positive
    # coefficient so the remaining negative terms can only reduce the score.
    mask = np.asarray(model["scorer"]["weights"][0]) >= 0
    while mask.sum() < keep:
        residual = train[:, ~mask].sum(1, keepdims=True)
        cost = ((residual - train) ** 2).mean(0)
        mask[np.argmin(np.where(mask, np.inf, cost))] = True
    test = np.asarray(rows["held_out"])
    bound = test[:, mask].sum(1) + model["scorer"]["bias"][0]
    threshold = model.get("threshold", model.get("abstain_logit"))
    exact = test.sum(1) + model["scorer"]["bias"][0]
    assert np.all(exact <= bound + 1e-8)
    print(name, hashlib.sha256(file.read_bytes()).hexdigest(), hex(sum(1 << i for i in np.flatnonzero(mask))),
          len(train), len(test), "certified", int(sum(bound <= threshold)), "rejections", int(sum(exact <= threshold)))


if __name__ == "__main__":
    fit(sys.argv[1], "deep-sets", 11)
    fit(sys.argv[2], "sampled", 10)
