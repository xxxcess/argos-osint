"""Train a standalone Vigil student. Run with --check to verify its frozen bytes."""
import argparse
import hashlib
import json
from pathlib import Path

from train import (ACTIONS, MODEL, WAIT, build, calibrate, export_native_replay,
                   forward, metrics, predict, probabilities, serialized)
import numpy as np

DEST = MODEL / "release-v2.json"
SCHEMA = "watch-distilled-relations-v2"


def relations(x):
    """Pool retained evidence only. Use saturated binary features to resist bursts."""
    focus = x[:, 4, 0]
    rows = x[:, 1:4].reshape(len(x), -1, x.shape[-1])
    same_interface = rows[:, :, 2] * rows[:, :, 14]
    peak = (rows[:, :, 16] * same_interface).max(1)
    jump = (focus[:, 16] - peak > 2 / 30) & (same_interface.sum(1) >= 2)
    return np.column_stack((
        focus[:, :11],
        (rows[:, :, 0] * rows[:, :, 11]).max(1),
        (rows[:, :, 4] * rows[:, :, 11]).max(1),
        (rows[:, :, 0] * rows[:, :, 13]).max(1),
        (rows[:, :, 0] * rows[:, :, 14]).max(1),
        (rows[:, :, 3] * rows[:, :, 12]).max(1),
        (rows[:, :, 3] * rows[:, :, 12] * rows[:, :, 15]).max(1),
        (rows[:, :, 4] * rows[:, :, 11] * rows[:, :, 14]).max(1),
        rows[:, :, 5].max(1), jump, np.ones(len(x))))


def train(teacher):
    frames, legal, labels, _, _ = build("train", None)
    x = relations(frames)
    logits = forward(frames, teacher)[0]
    soft = probabilities(logits / 2, legal)
    targets = .7 * soft + .3 * np.eye(len(ACTIONS))[labels]
    # Fit per-action log odds against Wait on legal examples only.
    logp = np.log(targets + .005)
    weights = []
    for i, mask in enumerate(legal.T):
        a = x[mask]
        b = logp[mask, i] - logp[mask, WAIT]
        weights.append(np.linalg.solve(a.T @ a + np.eye(a.shape[1]), a.T @ b))
    return np.array(weights).round(6)


def export_release_replay(path):
    student = json.loads(DEST.read_bytes())
    if student["schema"] != SCHEMA or student["actions"] != list(ACTIONS):
        raise ValueError("Unexpected student schema or action order")
    weights = np.asarray(student["weights"])
    return export_native_replay(path, DEST, lambda x: relations(x) @ weights.T)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--native-replay", type=Path)
    args = parser.parse_args()
    source = (MODEL / "v1.json").read_bytes()
    parent = json.loads(source)
    teacher = {k: np.asarray(v) for k, v in parent["weights"].items()}
    weights = train(teacher)
    frames, legal, labels, _, _ = build("calibration", None)
    threshold = float(calibrate(relations(frames) @ weights.T, legal, labels))
    artifact = serialized(dict(schema=SCHEMA, actions=ACTIONS, threshold=threshold,
                               teacher_sha256=hashlib.sha256(source).hexdigest(),
                               weights=weights.tolist())).encode()
    if args.check and DEST.read_bytes() != artifact:
        raise SystemExit("Vigil student differs from frozen bytes")
    print("threshold", threshold, "sha256", hashlib.sha256(artifact).hexdigest())
    for split in ("development", "holdout"):
        frames, legal, labels, _, _ = build(split, None)
        reference = predict(forward(frames, teacher)[0], legal, parent["threshold"])
        student = predict(relations(frames) @ weights.T, legal, threshold)
        print(split, "teacher", metrics(reference, legal, labels))
        print(split, "student", metrics(student, legal, labels), "agreement", int((reference == student).sum()))
        if np.any(~legal[np.arange(len(student)), student]) or set(student) != set(range(len(ACTIONS))):
            raise SystemExit("Missing or illegal Vigil capability")
        if (student == labels).sum() < (reference == labels).sum():
            raise SystemExit("Vigil quality regression")
    if not args.check:
        DEST.write_bytes(artifact)
    if args.native_replay:
        export_release_replay(args.native_replay)


if __name__ == "__main__":
    main()
