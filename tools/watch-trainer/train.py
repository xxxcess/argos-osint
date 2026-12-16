"""Generate realistic, inert Watch episodes, train on CPU, freeze, and evaluate."""

import argparse
from collections import Counter
import hashlib
import json
import os
from pathlib import Path

# Bound CPU usage and variation across BLAS thread configurations.
for variable in ("OPENBLAS_NUM_THREADS", "OMP_NUM_THREADS", "MKL_NUM_THREADS"):
    os.environ[variable] = "1"

import numpy as np

from network import fit, forward, probabilities
from scenarios import ACTIONS, FEATURES, SEED, SPLITS, eligible, encode, episode, record

WAIT = ACTIONS.index("wait")
ROOT = Path(__file__).resolve().parent
MODEL = ROOT.parents[1] / "crates/argos-osint-core/src/watch/model"


def serialized(value):
    return json.dumps(value, separators=(",", ":"), sort_keys=True, allow_nan=False) + "\n"


def build(split, directory):
    digest = hashlib.sha256()
    rows = []
    n = SPLITS[split][1]
    stream = None if directory is None else (directory / (split + ".jsonl")).open("wb")
    try:
        for index in range(n):
            example = episode(split, index)
            record = serialized(example).encode()
            digest.update(record)
            if stream:
                stream.write(record)
            rows.append(example)
    finally:
        if stream:
            stream.close()
    h = [e["observations"] for e in rows]
    allowed = np.array([eligible(events[-1]) for events in h])
    labels = np.array([ACTIONS.index(e["desired_action"]) for e in rows])
    if not np.all(allowed[np.arange(n), labels]):
        raise ValueError("oracle selected an ineligible action")
    return (np.stack([encode(events) for events in h]), allowed, labels, rows,
            dict(episodes=n, sha256=digest.hexdigest(),
                 observations=sum(map(len, h)),
                 kinds=Counter(e["kind"] for events in h for e in events),
                 first_ms=min(e["at_ms"] for events in h for e in events),
                 last_ms=max(e["at_ms"] for events in h for e in events)))


def predict(logits, allowed, threshold):
    probs = probabilities(logits, allowed)
    return np.where(probs.max(axis=1) >= threshold, probs.argmax(axis=1), WAIT)


def calibrate(logits, masks, truth):
    # Unnecessary inspection and missed inspection each count as one error.
    probs = probabilities(logits, masks)
    confidence = probs.max(axis=1)
    choices = probs.argmax(axis=1)
    return max(np.arange(50, 96, 5) / 100, key=lambda threshold:
               np.sum(np.where(confidence >= threshold, choices, WAIT) == truth))


def metrics(pred, allowed, expected):
    total = len(pred)
    return dict(total=total, exact=int(np.sum(pred == expected)),
                correct_actions=int(np.sum((pred == expected) & (pred != WAIT))),
                abstentions=int(np.sum(pred == WAIT)),
                unnecessary_actions=int(np.sum((pred != WAIT) & (expected == WAIT))),
                missed_actions=int(np.sum((pred == WAIT) & (expected != WAIT))),
                wrong_tool=int(np.sum((pred != WAIT) & (expected != WAIT) & (pred != expected))),
                ineligible=int(np.sum(~allowed[np.arange(total), pred])))


def run(directory, check):
    if directory:
        directory.mkdir(parents=True, exist_ok=True)
    x, m, y, _, train = build("train", directory)
    cx, cm, cy, _, calibration = build("calibration", directory)
    weights = fit(x, m, y, SEED)
    threshold = calibrate(forward(cx, weights)[0], cm, cy)
    # Train the same architecture on the current event alone as a history ablation.
    isolated = fit(x[:, -1:], m, y, SEED)
    isolated_threshold = calibrate(forward(cx[:, -1:], isolated)[0], cm, cy)
    artifact = dict(schema="watch-event-gru-v1", actions=ACTIONS, features=FEATURES,
                    threshold=threshold, training_sha256=train["sha256"],
                    weights={k: v.tolist() for k, v in weights.items()})
    frozen = serialized(artifact)
    report = dict(seed=SEED, splits=dict(train=train, calibration=calibration),
                  threshold=threshold, focus_only_threshold=isolated_threshold,
                  parameters=sum(v.size for v in weights.values()),
                  model_sha256=hashlib.sha256(frozen.encode()).hexdigest())
    previous_end = calibration["last_ms"]
    if train["last_ms"] >= calibration["first_ms"]:
        raise ValueError("overlapping training and calibration times")
    for split in ("development", "holdout"):
        tx, tm, ty, test_rows, test = build(split, directory)
        if previous_end >= test["first_ms"]:
            raise ValueError("overlapping evaluation times")
        previous_end = test["last_ms"]
        report["splits"][split] = test
        scores, probes = evaluate(tx, tm, ty, test_rows, weights, threshold,
                                  isolated, isolated_threshold, split)
        report[split] = scores
        if split == "development":
            development_probes = probes

    exports = {MODEL / "v1.json": frozen, MODEL / "probes.json": serialized(development_probes),
               ROOT / "evaluation.json": json.dumps(report, sort_keys=True, indent=2) + "\n"}
    for path, content in exports.items():
        if check:
            if path.read_text() != content:
                raise ValueError(f"drift in {path}")
        else:
            path.write_text(content)
    print(json.dumps(report["holdout"]["nontrivial"], indent=2))


def evaluate(tx, tm, ty, test_rows, weights, threshold, isolated, isolated_threshold, split):
    logits = forward(tx, weights)[0]
    selected = predict(logits, tm, threshold)
    first = np.array([next(i for i in (0, 5, 1, 2, 3, 4, WAIT) if row[i]) for row in tm])
    predictions = {
        "wait": np.full_like(ty, WAIT),
        "first_eligible": first,
        "focus_only": predict(forward(tx[:, -1:], isolated)[0], tm, isolated_threshold),
        "watch": selected,
    }
    stress = np.arange(len(ty)) % (5 if split == "development" else 2) == 0
    choice = tm.sum(axis=1) > 1
    report = dict(results={k: metrics(p, tm, ty) for k, p in predictions.items()},
                  nontrivial={k: metrics(p[choice], tm[choice], ty[choice])
                              for k, p in predictions.items()},
                  stress={k: metrics(p[stress], tm[stress], ty[stress])
                          for k, p in predictions.items()},
                  by_scenario={})
    for name in sorted(set(r["scenario"] for r in test_rows)):
        mask = np.array([r["scenario"] == name for r in test_rows])
        report["by_scenario"][name] = metrics(selected[mask], tm[mask], ty[mask])
    if split != "development":
        return report, []
    probes = []
    for index, name in enumerate(ACTIONS):
        candidates = np.flatnonzero((ty == index) & (selected == index))
        if not len(candidates):
            raise ValueError(f"no successful probe for {name}")
        pos = min(candidates, key=lambda i: len(test_rows[i]["observations"]))
        probes.append(dict(events=test_rows[pos]["observations"], selected=name,
                           logits=logits[pos].round(7).tolist()))
    return report, probes


def replay_boundaries():
    now = 4_000_000
    host = "replay.invalid"
    focus = record("request", "example-tool", now, host=host)

    def arrived(prior, current):
        return [dict(row, id=i) for i, row in enumerate([*prior, current], 1)]

    def history(ages):
        return [record("file", "synthetic.csv", now - age, host=host) for age in ages]

    for age in (15_000, 15_001, 60_000, 60_001, 600_000, 600_001, 3_600_000, 3_600_001):
        yield f"age-{age}", arrived(history([age]), focus), ACTIONS
    for size in (8, 9):
        yield f"bucket-{size}", arrived(history(range(size)), focus), ACTIONS
    ages = [600_001 + i for i in range(8)] + [60_001 + i for i in range(8)]
    ages += [15_001 + i for i in range(8)] + list(range(9))
    for size in (32, 33):
        yield f"arrival-{size}", arrived(history(ages[:size]), focus), ACTIONS
    yield "later-time", arrived(history([-1]), focus), ACTIONS
    late_arrival = arrived(history([0]), focus)
    late_arrival[0]["id"] = late_arrival[-1]["id"] + 1
    yield "later-arrival", late_arrival, ACTIONS
    for kind in ("gap", "lookup", "removed"):
        yield kind, arrived(history([0]), record(kind, "synthetic.csv", now)), ACTIONS
    blank = record("file", "synthetic.csv", now, host="", sha256="", ip="", app="")
    yield "empty-fields", arrived(history([0]), blank), ACTIONS
    yield "caller-mask", arrived(history([0]), focus), ("file_history", "destination")


def export_native_replay(path):
    _, _, _, legacy, receipt = build("holdout", None)
    model_bytes = (MODEL / "v1.json").read_bytes()
    model = json.loads(model_bytes)
    weights = {key: np.array(value) for key, value in model["weights"].items()}
    cases = [(f"legacy-{i}", row["observations"], ACTIONS) for i, row in enumerate(legacy)]
    cases.extend(replay_boundaries())
    x = np.stack([encode(events) for _, events, _ in cases])
    masks = np.array([[selected and (action in allowed or action == "wait")
                       for action, selected in zip(ACTIONS, eligible(events[-1]), strict=True)]
                      for _, events, allowed in cases])
    logits, _ = forward(x, weights)
    selected = predict(logits, masks, model["threshold"])
    manifest = dict(schema="watch-native-replay-v1", cases=len(cases),
                    legacy_cases=len(legacy), legacy_sha256=receipt["sha256"],
                    checkpoint_sha256=hashlib.sha256(model_bytes).hexdigest())
    with path.open("x", encoding="utf-8") as output:
        output.write(serialized(manifest))
        for (case_id, events, allowed), mask, scores, choice in zip(
                cases, masks, logits, selected, strict=True):
            bits = sum(1 << i for i, available in enumerate(mask) if available)
            output.write(serialized(dict(case_id=case_id, events=events, caller_eligible=allowed,
                                         eligible_mask=bits, logits=scores.tolist(),
                                         selected=ACTIONS[choice])))
    print(serialized(manifest), end="")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--export", type=Path, help="Directory for synthetic JSONL partitions")
    parser.add_argument("--data-only", action="store_true", help="Only generate the JSONL datasets")
    parser.add_argument("--check", action="store_true", help="Compare against committed artifacts")
    parser.add_argument("--native-replay", type=Path, help="Write frozen v1 native parity JSONL")
    args = parser.parse_args()
    if args.native_replay:
        if args.data_only or args.export or args.check:
            parser.error("--native-replay runs independently of --export, --data-only and --check")
        export_native_replay(args.native_replay)
    elif args.data_only:
        if not args.export or args.check:
            parser.error("--data-only requires --export and excludes --check")
        args.export.mkdir(parents=True, exist_ok=True)
        for name in SPLITS:
            print(name, build(name, args.export)[-1])
    else:
        run(args.export, args.check)
