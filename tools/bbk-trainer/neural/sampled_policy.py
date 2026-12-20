"""Fit the sampled-profile Deep Sets ranker on production-encoded examples.

Use the calibration partition to set the abstention threshold before scoring
the untouched test partition. Offline only. Runtime inference stays in Rust.
"""
import argparse
import hashlib
import json
from pathlib import Path

import numpy as np

LENSES = ("change_investigation", "entity_link_review")
WIDTH = 16


def load(path):
    data = {"train": [], "calibration": [], "held_out": []}
    seen = set()
    for line in path.read_text().splitlines():
        row = json.loads(line)
        if row["seed"] in seen or row["rows"] <= 256:
            raise ValueError("duplicate scenario seed or exhaustive profile")
        seen.add(row["seed"])
        for item in row["examples"]:
            inputs = item["input"]
            if (not inputs["fields"]["eligible"] or inputs["fields"]["lens"] not in LENSES
                    or not np.isclose(inputs["context"][0], 256 / row["rows"])):
                raise ValueError("invalid sampled recipe")
        data[row["split"]].append(row)
    if [len(split) for split in data.values()] != [2160, 240, 480]:
        raise ValueError("incomplete sample partitions")
    return data


def batch(cases):
    examples = [item for case in cases for item in case["examples"]]
    inputs = [e["input"] for e in examples]
    fields = [i["fields"] for i in inputs]
    def pad(key):
        values = [np.asarray(f[key]) for f in fields]
        count = np.array([len(v) for v in values])
        if min(count) == 0:
            raise ValueError("empty candidate set")
        x = np.zeros((len(inputs), max(count), values[0].shape[1]))
        for i, v in enumerate(values):
            x[i, :len(v)] = v
        weights = (np.arange(max(count)) < count[:, None]) / count[:, None]
        return x, weights[..., None]

    aux = np.asarray([i["context"] + [float(i["fields"]["lens"] == lens) for lens in LENSES]
                      + i.get("evidence", []) for i in inputs])
    labels = np.array([float(e["useful"]) for e in examples])
    return pad("columns"), pad("pairs"), aux, labels


def fit(train, *, batch_size=None):
    """Deterministic Adam on binary cross entropy, normalized within each set."""
    rng = np.random.default_rng(42)
    data = batch(train)
    groups = []
    if batch_size is not None:
        # Give each lens and label equal weight even when the planner rejects
        # nearly all spurious links or proposes many irrelevant comparisons.
        for i in range(len(LENSES)):
            for label in (0, 1):
                group = np.flatnonzero((data[2][:, 5+i] == 1) & (data[-1] == label))
                if not len(group):
                    raise ValueError("a training class is missing")
                groups.append(group)
        if batch_size < 4 or batch_size % 4:
            raise ValueError("batch size must be a positive multiple of four")
    params = {}
    for name, size, out in (("columns", 12, WIDTH), ("pairs", 4, WIDTH),
                            ("hidden", WIDTH * 2 + data[2].shape[1], WIDTH), ("scorer", WIDTH, 1)):
        params[name] = rng.normal(0, np.sqrt(2 / size), (size, out))
        params[name + "_bias"] = np.zeros(out)
    first = {k: np.zeros_like(v) for k, v in params.items()}
    second = {k: np.zeros_like(v) for k, v in params.items()}
    for step in range(1, 401):
        sample = data
        if batch_size is not None:
            indices = np.concatenate([rng.choice(g, size=batch_size // 4) for g in groups])
            columns, pairs, aux, labels = data
            sample = (tuple(x[indices] for x in columns), tuple(x[indices] for x in pairs),
                      aux[indices], labels[indices])
        scores, grads = forward(params, sample, train=True)
        if not np.isfinite(scores).all():
            raise ValueError("nonfinite training logits")
        for name, grad in grads.items():
            first[name] = .9 * first[name] + .1 * grad
            second[name] = .999 * second[name] + .001 * grad**2
            params[name] -= .012 * (first[name] / (1 - .9**step)) / (
                np.sqrt(second[name] / (1 - .999**step)) + 1e-8)
    return params


def forward(params, data, train=False):
    columns, pairs, aux, labels = data
    def layer(key, x):
        return x @ params[key] + params[key + "_bias"]

    branches = {"columns": columns, "pairs": pairs}
    enc = {key: np.maximum(0, layer(key, x)) for key, (x, _) in branches.items()}
    # Contract the set axis directly instead of allocating a weighted copy.
    pooled = [np.einsum("bsw,bs->bw", enc[key], weights[..., 0])
              for key, (_, weights) in branches.items()]
    inputs = np.concatenate([*pooled, aux], axis=1)
    hidden = np.maximum(0, layer("hidden", inputs))
    scores = layer("scorer", hidden).ravel()
    if not train:
        return scores

    grads = {}
    def backward(key, x, delta, *, propagate=True):
        d = delta.reshape(-1, delta.shape[-1])
        grads[key] = x.reshape(-1, x.shape[-1]).T @ d
        grads[key + "_bias"] = d.sum(axis=0)
        if propagate:
            return delta @ params[key].T

    delta = (1 / (1 + np.exp(-scores)) - labels)[:, None] / len(scores)
    d_hidden = backward("scorer", hidden, delta) * (hidden > 0)
    d_inputs = backward("hidden", inputs, d_hidden)
    for i, (key, (x, weights)) in enumerate(branches.items()):
        dx = d_inputs[:, None, i * WIDTH:(i + 1) * WIDTH] * weights
        # Columns and pairs are fixed inputs, so only parameter gradients are needed.
        backward(key, x, dx * (enc[key] > 0), propagate=False)
    return scores, grads


def export(path, output):
    data = load(path)
    params = fit(data["train"])
    cal = batch(data["calibration"])
    negatives = forward(params, cal)[cal[-1] == 0]
    # Require a positive logit with a margin over every calibration false positive.
    threshold = max(1.0, float(negatives.max()) + .5)
    scores = iter(forward(params, batch(data["held_out"])))
    useful = [0, 0]
    unsupported = available = 0
    probes = {}
    for case in data["held_out"]:
        choices = []
        available += any(e["useful"] for e in case["examples"])
        for e in case["examples"]:
            score = float(next(scores))
            idx = LENSES.index(e["input"]["fields"]["lens"])
            probes.setdefault((idx, e["useful"]), {"observation": e["input"], "logit": score})
            if score > threshold:
                choices.append((score, idx, e["useful"]))
        if choices:
            _, idx, ok = max(choices, key=lambda choice: choice[0])
            useful[idx] += ok
            unsupported += not ok
    print(json.dumps(dict(held_out=len(data["held_out"]), available=available, useful=useful,
                          unsupported=unsupported, threshold=threshold)))
    if (unsupported or min(useful) < 10 or sum(useful) < .70 * available
            or len(probes) != 4 or threshold > 20):
        raise ValueError("sampled policy did not qualify")
    artifact = dict(schema="profile-bottom-k-v1", sample_rows=256,
                    fixtures_sha256=hashlib.sha256(path.read_bytes()).hexdigest(),
                    training_cases=len(data["train"]), held_out_cases=len(data["held_out"]),
                    useful=useful, unsupported=unsupported, threshold=threshold,
                    probes=list(probes.values()))
    for key in ("columns", "pairs", "hidden", "scorer"):
        artifact[key] = dict(weights=params[key].T.tolist(), bias=params[key + "_bias"].tolist())
    output.write_text(json.dumps(artifact, indent=2, allow_nan=False) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scenarios", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    export(args.scenarios, args.output)
