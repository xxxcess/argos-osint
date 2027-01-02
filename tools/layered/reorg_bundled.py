"""One-decision overrides of packaged evidence connectivity. No policy state."""
import argparse
from collections import Counter
import hashlib
import json
from math import comb
from pathlib import Path
import sys

import numpy as np

from reorg_bundled_inputs import N, TRAIN, TEST
from topology_bundled import TOOLS, descriptor, fields, fit_gain, timing

PRICE = 0.02
MISS_PENALTY = 4.0
VIGIL_TRAIN, VIGIL_TEST = 782101, 782102


def fit(x, correct, missed=None):
    """Fit both selectors on exactly the same rows and features."""
    gains = correct.astype(float) - correct[:, :1]
    utility = gains.copy()
    if missed is not None:
        utility -= MISS_PENALTY * (missed & ~missed[:, :1])
    return {"learned": fit_gain(x, gains), "selective": fit_gain(x, utility)}


def choose(x, weights, available=None):
    """Inputs are observed descriptors, fixed weights and optional visible masks."""
    scores = x @ weights
    if available is not None:
        scores[:, 1:] -= PRICE
        scores[~available] = -np.inf
    return scores.argmax(axis=1)


def paired(base, hits):
    added = int(np.sum(hits & ~base))
    lost = int(np.sum(base & ~hits))
    n = added + lost
    # Exact two-sided paired sign test on changed correctness. Descriptive only.
    tail = sum(comb(n, k) for k in range(min(added, lost)+1))
    return dict(added=added, lost=lost, net=added-lost, sign_p=min(1., 2*tail / (1 << n)))


def vigil_design(x, ids):
    count = x[..., :7].sum((1, 2, 3))
    related = x[..., ids].any(-1).sum((1, 2))
    return np.column_stack((np.ones(len(x)), count, related, count-related,
                            x[..., ids].sum((1, 2))))


def vigil_available(features, legal):
    # Avoid paying to select an unchanged context or a forced action.
    free = legal.sum(axis=1) > 1
    return np.column_stack((np.ones(len(features), bool), free & (features[:, 3] > 0),
                            free & (features[:, 1] > 1)))


def filtered(x, ids, route):
    """Preserve frame order and focus. No slot is refilled."""
    keep = np.where((route == 2)[:, None, None], x[..., -1] > 0,
                    (route == 0)[:, None, None] | x[..., ids].any(-1))
    return x * keep[..., None]


def vigil():
    sys.path.insert(0, str(TOOLS/"watch-trainer"))
    import challenge
    from network import forward
    from scenarios import ACTIONS, FEATURES, eligible, encode
    from train import MODEL, predict
    raw = (MODEL/"v1.json").read_bytes()
    model = json.loads(raw)
    if tuple(model["actions"]) != ACTIONS or tuple(model["features"]) != FEATURES:
        raise ValueError("model schema mismatch")
    weights = {k: np.asarray(v) for k, v in model["weights"].items()}
    ids = [FEATURES.index(k) for k in ("same_host", "same_ip", "same_digest",
                                       "same_subject", "focus")]

    def cohort(seed):
        rows = [challenge.case(g, i, seed=seed)
                for g in (*challenge.STRATA, challenge.CONTRACT)
                for i in range(256 if g == challenge.CONTRACT else 400)]
        x = np.stack([encode(row["observations"]) for row in rows])
        legal = np.array([eligible(row["observations"][-1]) for row in rows])
        return rows, x, legal

    def routes(x, legal, mode):
        if isinstance(mode, int):
            return np.full(len(x), mode)
        features = vigil_design(x, ids)
        allowed = vigil_available(features, legal) if mode == "selective" else None
        return choose(features, gates[mode], allowed)

    def run(x, legal, mode):
        if mode != 0:
            x = filtered(x, ids, routes(x, legal, mode))
        return predict(forward(x, weights)[0], legal, model["threshold"])

    def grade(rows, actions):
        hits = np.array([ACTIONS[i] in row["desired"] for i, row in zip(actions, rows, strict=True)])
        required = np.array([len(r["desired"]) == 1 and "wait" not in r["desired"]
                             and r["group"] != challenge.CONTRACT for r in rows])
        return hits, required & (actions == ACTIONS.index("wait"))

    train, x, legal = cohort(VIGIL_TRAIN)
    grades = [grade(train, run(x, legal, m)) for m in range(3)]
    correct, missed = [np.column_stack(parts) for parts in zip(*grades, strict=True)]
    gates = fit(vigil_design(x, ids), correct, missed)
    rows, x, legal = cohort(VIGIL_TEST)
    identity = filtered(x, ids, np.zeros(len(rows), dtype=int))
    if not np.array_equal(x, identity):
        raise ValueError("baseline identity mismatch")
    base = run(x, legal, 0)
    base_hits, base_misses = grade(rows, base)
    results = {}
    for mode, name in ((0, "bundled"), (1, "related"), (2, "current"),
                       ("learned", "learned"), ("selective", "selective")):
        route = routes(x, legal, mode)
        a = run(x, legal, mode)
        hits, misses = grade(rows, a)
        stats = challenge.score(rows, [ACTIONS[i] for i in a])
        if stats["unsupported"] or int(misses.sum()) != stats["counts"]["missed"]:
            raise ValueError("unsupported action or inconsistent misses")

        def once(i):
            single = run(x[i:i+1], legal[i:i+1], mode)
            if single[0] != a[i]:
                raise ValueError("online mismatch")

        switched = int((route != 0).sum())
        new_misses = int((misses & ~base_misses).sum())
        change = paired(base_hits, hits)
        results[name] = dict(**stats, n=len(a), hits=int(hits.sum()),
            routes=np.bincount(route, minlength=3).tolist(), switches=switched,
            changed=int((a != base).sum()), paired=change, new_misses=new_misses,
            recovered=int((base_misses & ~misses).sum()),
            net_utility=change["net"]-MISS_PENALTY*new_misses-PRICE*switched,
            **timing(once, len(a)))
    return dict(hash=hashlib.sha256(raw).hexdigest(), threshold=model["threshold"],
                seeds=[VIGIL_TRAIN, VIGIL_TEST], train_n=len(train),
                price=PRICE, miss_penalty=MISS_PENALTY, results=results,
                weights={name: g.tolist() for name, g in gates.items()})


def studio_choice(options, mode, gates):
    if mode != "selective" or len(options) < 2:
        return fields(options, mode, gates.get("learned"))
    vector = descriptor([p["score"] for p in options])
    gains = vector @ gates["selective"]
    route = int(gains.argmax())
    return fields(options, route if gains[route] > PRICE else 0)


def studio_rows(data, key):
    for row in data:
        options = [p for p in row["candidates"] if p["primary"] or key == "expanded"]
        grades = dict(row["grades"])
        base = row["base"][key]
        if fields(options, 0)[0] != base or any(p["candidate_id"] not in grades for p in options):
            raise ValueError("inconsistent audited candidates")
        yield options, grades, base


def studio(inputs):
    data = json.loads(inputs.read_text())
    for subset, first in (("training", TRAIN), ("synthetic", TEST)):
        if [r["table"] for r in data[subset]] != list(range(first, first+N)):
            raise ValueError("incomplete or misordered Studio audit")
    if len(set(r["table"] for r in data["public"])) != 7 or TRAIN+N > TEST:
        raise ValueError("invalid panel")
    if hashlib.sha256((TOOLS.parent/"services/api-host/models/analysis-sampled.json").read_bytes()
                      ).hexdigest() != data["model"]:
        raise ValueError("changed Studio model")
    result = dict(model=data["model"], trainer=data["trainer"], price=PRICE,
                  train_start=TRAIN, test_start=TEST, train_n=N,
                  replay_wall_seconds=data["replay_wall_seconds"],
                  snapshots=[r["table"] for r in data["public"]])
    for key in ("primary", "expanded"):
        design, grades = [], []
        for candidates, labels, _ in studio_rows(data["training"], key):
            if len(candidates) < 2:
                continue
            design.append(descriptor([p["score"] for p in candidates]))
            grades.append([labels[fields(candidates, m)[0]] == "hit" for m in range(3)])
        x = np.array(design).reshape(-1, 5)
        y = np.array(grades, dtype=float).reshape(-1, 3)
        gates = fit(x, y)
        result[key] = dict(train_alternatives=len(x), train_contrasts=int(np.ptp(y, axis=1).sum()),
                           weights={k: v.tolist() for k, v in gates.items()})
        for source in ("synthetic", "public"):
            cases = list(studio_rows(data[source], key))
            base_hits = np.array([labels.get(base) == "hit" for _, labels, base in cases])
            alternatives = [i for i, (c, _, _) in enumerate(cases) if len(c) > 1]
            report = {}
            for mode, name in ((0, "bundled"), (1, "shared"), (2, "mixed"),
                               ("learned", "learned"), ("selective", "selective")):
                routes, counts, hits = Counter(), Counter(), []
                changed = 0
                for c, labels, base in cases:
                    selected, graph = studio_choice(c, mode, gates)
                    grade = "abstain" if selected is None else labels[selected]
                    counts[grade] += 1
                    hits.append(grade == "hit")
                    changed += int(selected != base)
                    routes[graph] += 1

                def once(i):
                    return studio_choice(cases[i][0], mode, gates)

                switches = len(cases) - routes[0]
                result_row = dict(n=len(cases), counts=counts, changed=changed,
                                  routes=[routes[i] for i in range(3)], switches=switches,
                                  alternatives=len(alternatives), **timing(once, len(cases)))
                if alternatives:
                    result_row["on_alternatives"] = timing(lambda j: once(alternatives[j]),
                                                           len(alternatives))
                if source == "synthetic":
                    change = paired(base_hits, np.array(hits))
                    result_row.update(paired=change, net_utility=change["net"]-PRICE*switches)
                report[name] = result_row
            result[key][source] = report
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("domain", choices=("studio", "vigil"))
    parser.add_argument("--inputs", type=Path, help="Studio Rust audit JSON")
    args = parser.parse_args()
    if args.domain == "studio" and args.inputs is None:
        parser.error("--inputs is required for Studio")
    print(json.dumps(studio(args.inputs) if args.domain == "studio" else vigil(),
                     allow_nan=False, indent=2))
