"""Distill the bundled checkpoint's seven scores. Only training and calibration fit the gate."""
import hashlib
import json

from train import MODEL, build, forward, predict, serialized
import numpy as np

DEST = MODEL / "distilled-v1.json"


def inputs(split, weights):
    x, legal, labels, _, _ = build(split, None)
    target = forward(x, weights)[0]
    # Focus, per-age-bucket match counts and total counts of each event kind.
    previous = x[:, :4]
    features = np.column_stack((x[:, 4, 0, :11], previous[:, :, :, 11:16].sum(axis=2).reshape(len(x), -1),
                                previous[:, :, :, :7].sum(axis=(1, 2)), np.ones(len(x))))
    return features, legal, target, labels


def score(x, legal, teacher, weights, threshold):
    student = np.where(legal, x @ weights.T, -np.inf)
    top = np.sort(student, axis=1)[:, -2:]
    return student.argmax(1), top[:, 1] - top[:, 0], predict(teacher, legal, threshold)


def fit():
    contents = (MODEL / 'v1.json').read_bytes()
    model = json.loads(contents)
    network = {k: np.asarray(v) for k, v in model['weights'].items()}
    x, _, y, _ = inputs('train', network)
    w = np.linalg.solve(x.T @ x + np.eye(x.shape[1]), x.T @ y).T.round(6)
    x, legal, y, _ = inputs('calibration', network)
    p, gap, truth = score(x, legal, y, w, model['threshold'])
    threshold = []
    for action in range(len(w)):
        good = (p == action) & (legal.sum(1) > 1) & (p != 6) & (x[:, 2] == 0)
        floor = max(5., gap[good & (truth != p)].max(initial=0.) + 1.)
        threshold.append(round(float(floor), 5) if (good & (gap >= floor)).sum() >= 20 else None)
    return dict(teacher_sha256=hashlib.sha256(contents).hexdigest(),
                weights=w.tolist(), margins=threshold), model


if __name__ == '__main__':
    student, model = fit()
    DEST.write_text(serialized(student))
    network = {k: np.asarray(v) for k, v in model['weights'].items()}
    for split in ('development', 'holdout'):
        x, legal, y, labels = inputs(split, network)
        p, gap, truth = score(x, legal, y, np.array(student['weights']), model['threshold'])
        take = (legal.sum(1) > 1) & (x[:, 2] == 0) & (gap >= np.array([v or np.inf for v in student['margins']])[p])
        print(split, len(x), int(take.sum()), int((take & (p != truth)).sum()),
              int((np.where(take, p, truth) == labels).sum()), int((truth == labels).sum()))
