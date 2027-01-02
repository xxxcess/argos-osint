"""Can a second option cover errors at a fixed review budget? Offline only."""
import argparse
from collections import Counter
from dataclasses import dataclass
import hashlib
import json
from math import comb, isfinite
from pathlib import Path
import sys

import numpy as np

from cognition_bundled_inputs import TRAIN, TEST, N
from reorg_bundled import studio_rows
from topology_bundled import TOOLS, fields, fit_gain, timing

VIGIL_SEEDS = (783101, 783102)
RANDOM_SEED = 2057


@dataclass(frozen=True)
class Rival:
    option: str
    features: tuple


def rival(top, scores):
    """Preserve a thresholded wait even if the legal score leader differs."""
    if not scores and top is None:
        return None
    if top not in scores or not all(map(isfinite, scores.values())):
        raise ValueError("invalid scores or unsupported decision")
    if len(scores) < 2:
        return None
    order = sorted(scores, key=scores.get, reverse=True)
    first, second = order[:2]
    gap = scores[first] - scores[second]
    return Rival(second if first == top else first,
                 (1., len(order), scores[first], gap, float(top != first)))


def fit(opportunities, added):
    train = [(r.features, hit) for r, hit in zip(opportunities, added, strict=True) if r]
    if not train:
        raise ValueError("no training alternatives")
    x, y = map(np.asarray, zip(*train))
    w = fit_gain(x, y.astype(float))
    # Use the identical dot product at calibration and inference for tied rows.
    benefit = [v @ w for v in x]
    return dict(n=len(train), extra=int(y.sum()), weights=w,
                gap=float(np.quantile(x[:, 3], .2)),
                cutoff=max(0., float(np.quantile(benefit, .8))))


def show(item, mode, gate):
    if item is None:
        return False
    if mode == "all":
        return True
    if mode == "gap":
        return item.features[3] <= gate["gap"]
    if mode == "learned":
        return item.features @ gate["weights"] > gate["cutoff"]
    raise ValueError(mode)


def control(eligible, budget):
    idx = np.flatnonzero(eligible)
    sample = np.random.default_rng(RANDOM_SEED).permutation(idx)[:budget]
    out = np.zeros(len(eligible), bool)
    out[sample] = True
    return out


def tail(n, good, k, hits):
    """Exact upper tail for uniform sampling without replacement."""
    return sum(comb(good, j)*comb(n-good, k-j)
               for j in range(hits, min(k, good)+1)) / comb(n, k)


def evaluate(train, test, online, review):
    tr, correct, extra, _ = train
    gate = fit(tr, np.array(extra) & ~np.array(correct))
    items, hits, second, missed = test
    possible = np.array([r is not None for r in items])
    n = int(possible.sum())
    gain = np.array(second) & ~np.array(hits)
    if (gain & ~possible).any():
        raise ValueError("credit without an eligible alternative")

    def cpu(mode, answers):
        def once(i):
            if online(i, mode, gate) != answers[i]:
                raise ValueError("online proposal mismatch")
        return timing(once, len(items))

    out = dict(n=len(items), top_hits=int(sum(hits)), alternatives=n,
               train={**gate, "weights": gate["weights"].tolist()},
               base=cpu("base", [None]*len(items)))
    for mode in ("all", "gap", "learned"):
        reveal = np.array([show(r, mode, gate) for r in items])
        answers = [r.option if use else None for r, use in zip(items, reveal, strict=True)]
        k = int(reveal.sum())
        uniform = control(possible, k)
        added = int((reveal & gain).sum())
        total = int(gain.sum())
        # This diagnostic flags correct first choices contradicted by wrong options.
        at_risk = int((reveal & hits & ~np.array(second)).sum())
        out[mode] = dict(at_risk=at_risk, shown=k, added=added, covered=out["top_hits"]+added,
                         missed_with_option=int((reveal & gain & missed).sum()),
                         random_added=int((uniform & gain).sum()),
                         random_expected=k*total/n if n else 0.,
                         random_tail=tail(n, total, k, added),
                         review_only=timing(lambda i: review(i, mode, gate), len(items)),
                         **cpu(mode, answers))
    return out


def vigil():
    sys.path.insert(0, str(TOOLS/"watch-trainer"))
    import challenge
    from network import forward, probabilities
    from scenarios import ACTIONS, FEATURES, eligible, encode
    from train import MODEL, predict

    raw = (MODEL/"v1.json").read_bytes()
    model = json.loads(raw)
    if tuple(model["actions"]) != ACTIONS or tuple(model["features"]) != FEATURES:
        raise ValueError("model schema mismatch")
    weights = {k: np.asarray(v) for k, v in model["weights"].items()}
    threshold = model["threshold"]

    def cohort(seed):
        rows = [challenge.case(g, i, seed=seed)
                for g in (*challenge.STRATA, challenge.CONTRACT)
                for i in range(256 if g == challenge.CONTRACT else 400)]
        x = np.stack([encode(row["observations"]) for row in rows])
        legal = np.array([eligible(row["observations"][-1]) for row in rows])
        logits = forward(x, weights)[0]
        base = predict(logits, legal, threshold)
        probs = probabilities(logits, legal)

        def alternative(i, p):
            return rival(ACTIONS[base[i]], {ACTIONS[j]: p[j] for j in np.flatnonzero(legal[i])})

        items = [alternative(i, p) for i, p in enumerate(probs)]
        top = [ACTIONS[i] for i in base]
        hits = [a in r["desired"] for r, a in zip(rows, top, strict=True)]
        second = [v is not None and v.option in r["desired"]
                  for r, v in zip(rows, items, strict=True)]
        missed = [r["group"] != challenge.CONTRACT and len(r["desired"]) == 1
                  and a == "wait" and not hit for r, a, hit in zip(rows, top, hits, strict=True)]
        stats = challenge.score(rows, top)
        if stats["unsupported"] or sum(missed) != stats["counts"]["missed"]:
            raise ValueError("mandatory miss or eligibility mismatch")

        def review(i, mode, gate, z=None):
            if z is None:
                z = logits[i:i+1]
            item = alternative(i, probabilities(z, legal[i:i+1])[0])
            return item.option if show(item, mode, gate) else None

        def online(i, mode, gate):
            z = forward(x[i:i+1], weights)[0]
            mask = legal[i:i+1]
            if predict(z, mask, threshold)[0] != base[i]:
                raise ValueError("online action mismatch")
            if mode != "base":
                return review(i, mode, gate, z)

        return (items, hits, second, missed), online, review, stats

    train = cohort(VIGIL_SEEDS[0])[0]
    test, online, review, stats = cohort(VIGIL_SEEDS[1])
    return dict(model=hashlib.sha256(raw).hexdigest(), seeds=VIGIL_SEEDS,
                threshold=threshold, actions=stats, **evaluate(train, test, online, review))


def studio(inputs):
    data = json.loads(inputs.read_text())
    for subset, first in (("training", TRAIN), ("synthetic", TEST)):
        if [r["table"] for r in data[subset]] != list(range(first, first+N)):
            raise ValueError("incomplete or misordered Studio audit")
    model_path = TOOLS.parent/"services/api-host/models/analysis-sampled.json"
    if hashlib.sha256(model_path.read_bytes()).hexdigest() != data["model"]:
        raise ValueError("changed Studio model")
    snapshots = [r["table"] for r in data["public"]]
    if len(snapshots) != 7 or len(set(snapshots)) != 7 or TRAIN+N > TEST:
        raise ValueError("invalid panel")
    out = dict(model=data["model"], trainer=data["trainer"], train_start=TRAIN,
               test_start=TEST, train_n=N, snapshots=snapshots,
               replay_wall_seconds=data["replay_wall_seconds"])

    def alternative(options, base):
        if len(options) < 2:
            return None
        scores = {o["candidate_id"]: o["score"] for o in options}
        if len(scores) != len(options):
            raise ValueError("duplicate candidate ID")
        return rival(base, scores)

    def cohort(subset, key):
        rows = list(studio_rows(data[subset], key))
        items = [alternative(c, top) for c, _, top in rows]
        grades = [labels[top] if top is not None else "abstain" for _, labels, top in rows]
        second = [r is not None and labels[r.option] == "hit"
                  for r, (_, labels, _) in zip(items, rows, strict=True)]

        def review(i, mode, gate):
            if mode == "learned" and not gate["extra"]:
                return None
            options, _, top = rows[i]
            item = alternative(options, top)
            return item.option if show(item, mode, gate) else None

        def online(i, mode, gate):
            options, _, audited = rows[i]
            top = fields(options, 0)[0]
            if top != audited:
                raise ValueError("online decision mismatch")
            if mode != "base":
                return review(i, mode, gate)

        panel = items, [g == "hit" for g in grades], second, [False]*len(items)
        return panel, online, review, Counter(grades)

    for key in ("primary", "expanded"):
        train = cohort("training", key)[0]
        test, online, review, grades = cohort("synthetic", key)
        public, _, _, ungraded = cohort("public", key)
        out[key] = dict(grades=grades, public=ungraded,
                        public_alternatives=sum(r is not None for r in public[0]),
                        **evaluate(train, test, online, review))
    return out


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("domain", choices=("studio", "vigil"))
    parser.add_argument("--inputs", type=Path)
    args = parser.parse_args()
    if args.domain == "studio" and args.inputs is None:
        parser.error("--inputs is required for Studio")
    print(json.dumps(studio(args.inputs) if args.domain == "studio" else vigil(), allow_nan=False))
