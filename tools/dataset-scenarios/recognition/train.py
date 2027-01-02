"""Fit small source-disjoint research heads. Never updates a shipping artifact."""
import argparse
import csv
import json
import time
from pathlib import Path

import numpy as np
from sklearn.ensemble import ExtraTreesClassifier
from sklearn.linear_model import LogisticRegression
from sklearn.preprocessing import StandardScaler

from panel import panel, prepare

SEED = 412
ROUNDS = ("logistic", "contrast", "mined", "distilled", "calibrated",
          "interactions", "deeper_teacher", "soft_targets", "regularized")
# Coverage and recurring-group support can be counted. Evaluate their proxies
# too, but do not let them drive model selection for less decidable questions.
LEARNED = ("match", "stability", "utility")


def metrics(y, hit):
    tn, fp, fn, tp = np.bincount(2 * y.astype(int) + hit.astype(int), minlength=4).tolist()
    pos, neg = tp + fn, tn + fp
    recall = tp / pos if pos else None
    return dict(n=len(y), tp=tp, fp=fp, tn=tn, fn=fn,
                accuracy=(tp + tn) / len(y),
                precision=tp / (tp + fp) if tp + fp else None, recall=recall,
                balanced=(recall + tn / neg) / 2 if pos and neg else None)


def fit(z, y, w, c=.3):
    return LogisticRegression(C=c, max_iter=1500).fit(z, y, sample_weight=w)


def expand(raw, interactions):
    if not interactions:
        return raw
    # Only quadratic terms. No task ID, source, name, key, time or label.
    a, b = np.triu_indices(raw.shape[1])
    return np.column_stack((raw, raw[:, a] * raw[:, b]))


def student(train, round_id):
    src, _, raw, y = train[:4]
    x = expand(raw, round_id >= 5)
    scale = StandardScaler().fit(x)
    z = scale.transform(x)
    w = np.where(y, .5 / y.mean(), .5 / (1 - y.mean()))
    if round_id >= 2:
        # Label hard negatives using another source's predictions, never
        # the fitted model's in-sample errors or test cases.
        original = w.copy()
        for domain in np.unique(src):
            other = src != domain
            if np.unique(y[other]).size == 2:
                held = ~other
                pilot = fit(z[other], y[other], original[other])
                hard = ~y[held] & (pilot.decision_function(z[held]) > 0)
                w[np.flatnonzero(held)[hard]] *= 2
    mix = 0 if round_id < 3 else .75 if round_id >= 7 else .4
    # A forest is the training-only teacher. Mix its class distributions
    # into the binary cross-entropy target, without persisting raw rows.
    target = y.astype(float)
    if mix:
        teacher = ExtraTreesClassifier(n_estimators=96, max_depth=9 if round_id >= 6 else 5,
                                       min_samples_leaf=2, random_state=SEED)
        teacher.fit(x, y, sample_weight=w)
        target = mix * teacher.predict_proba(x)[:, 1] + (1 - mix) * target
    data = [z, z]
    labels = [np.ones(len(z)), np.zeros(len(z))]
    weights = [w * target, w * (1 - target)]
    if round_id >= 1:
        # Pairwise logistic ranking on nearest opposite-class examples.
        # Centered signed differences share the classifier coefficients.
        pos, neg = z[y], z[~y]
        delta = np.stack([p - neg[np.argmin(np.sum((p - neg) ** 2, axis=1))] for p in pos])
        data.extend([delta, -delta])
        labels.extend([np.ones(len(pos)), np.zeros(len(pos))])
        weights.extend([np.full(len(pos), len(y) / len(pos) * .15)] * 2)
    clf = fit(np.vstack(data), np.concatenate(labels), np.concatenate(weights),
              .03 if round_id >= 8 else .3)
    coeff = clf.coef_[0] / scale.scale_
    return dict(round=ROUNDS[round_id], interactions=round_id >= 5,
                bias=float(clf.intercept_[0] - coeff @ scale.mean_),
                threshold=0., weights=coeff.tolist())


def margin(model, x):
    return expand(x, model["interactions"]) @ model["weights"] + model["bias"]


def predict(model, x):
    return margin(model, x) > model["threshold"]


def calibrate(scores, y):
    # Restrict threshold search to 17 predeclared logit cutoffs.
    grid = np.arange(-2., 2.01, .25)
    return float(max(grid, key=lambda t: (metrics(y, scores > t)["balanced"], -abs(t))))


def optimize(train, tune):
    heads, results, best = {}, [], {}
    stale = 0
    high = -1.
    for i, name in enumerate(ROUNDS):
        values = {}
        for task in train:
            _, _, x, y = tune[task][:4]
            head = student(train[task], i)
            if i >= 4:
                head["threshold"] = calibrate(margin(head, x), y)
            score = metrics(y, predict(head, x))["balanced"]
            values[task] = score
            if score > best.get(task, -1):
                best[task] = score
                heads[task] = head
        macro = float(np.mean([best[k] for k in LEARNED]))
        if macro >= high + .01:
            high, stale = macro, 0
        else:
            stale += 1
        results.append(dict(candidate=name, **values, best_macro=macro,
                            below_one_point=stale))
        # Always complete the five required stages before testing a plateau.
        if i >= 6 and stale >= 2:
            break
    return heads, results


def speed(head, x):
    """Warm scalar Python+NumPy decision overhead on precomputed features."""
    weights = np.asarray(head["weights"])
    bias = head["bias"] - head["threshold"]
    a, b = np.triu_indices(x.shape[1])
    def decide(row):
        if head["interactions"]:
            row = np.concatenate((row, row[a] * row[b]))
        return row @ weights + bias > 0

    if not np.array_equal([decide(r) for r in x], predict(head, x)):
        raise ValueError("Batch/scalar difference")
    times = []
    for i in range(11):
        for row in x:
            start = time.perf_counter_ns()
            decide(row)
            times.append(time.perf_counter_ns() - start)
    return dict(p50_ns=int(np.median(times)), p95_ns=int(np.percentile(times, 95)),
                coefficient_bytes=weights.nbytes + 16)


def write_csv(path, rows):
    with path.open("w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=list(rows[0]))
        writer.writeheader()
        writer.writerows(rows)


def evaluate(test, heads, out):
    results, decisions, speed_rows = [], [], []
    for task, head in heads.items():
        src, key, x, y, old, early, rule = test[task]
        hit = predict(head, x)
        speed_rows.append(dict(task=task, **speed(head, x)))
        # In the match panel the reference is exact title equality, not Studio.
        for method, h in [("reference", old), ("early", early), ("rule", rule), ("learned", hit)]:
            for name in ["ALL", *np.unique(src)]:
                mask = src == name if name != "ALL" else np.ones(len(src), bool)
                results.append(dict(task=task, method=method, source=name, **metrics(y[mask], h[mask])))
        for i in range(len(src)):
            decisions.append(dict(task=task, source=src[i], locator=key[i], supported=int(y[i]),
                                  reference=int(old[i]), early=int(early[i]), rule=int(rule[i]),
                                  learned=int(hit[i])))
    write_csv(out / "test.csv", results)
    write_csv(out / "decisions.csv", decisions)
    write_csv(out / "speed.csv", speed_rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("data", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--fetch", action="store_true", help="Download missing pinned public inputs")
    parser.add_argument("--record", type=Path, help="Record this public fetch for Vigil replay")
    parser.add_argument("--evaluate", action="store_true", help="Evaluate frozen heads without fitting")
    args = parser.parse_args()
    args.out.mkdir(exist_ok=True, parents=True)
    path = args.out / "research.json"
    prepare(args.data, args.fetch, args.record)
    if args.evaluate:
        heads = json.loads(path.read_text())
        evaluate(panel(args.data, "test"), heads, args.out)
    else:
        train, tune = (panel(args.data, k) for k in ("train", "tune"))
        heads, steps = optimize(train, tune)
        write_csv(args.out / "tuning.csv", steps)
        path.write_text(json.dumps(heads, indent=2, sort_keys=True) + "\n")


if __name__ == "__main__":
    main()
