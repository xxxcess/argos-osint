"""Select evidence connectivity for the checked-in models. No veto or threshold edits."""
import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import sys
from time import thread_time_ns

import numpy as np

TOOLS = Path(__file__).resolve().parents[1]


def fit_gain(x, y):
    # Use only training examples with an actual alternative.
    return np.linalg.solve(x.T@x + np.eye(x.shape[1]), x.T@y)


def timing(run, n):
    ms = []
    for i in range(n+40):
        start = thread_time_ns()
        run(i % n)
        ms.append((thread_time_ns()-start)/1e6)
    return dict(zip(("cpu_mean_ms", "cpu_p50_ms", "cpu_p95_ms"),
                    [np.mean(ms[40:]), *np.percentile(ms[40:], [50, 95])]))


def vigil():
    sys.path.insert(0, str(TOOLS/"watch-trainer"))
    import challenge
    from network import forward
    from scenarios import ACTIONS, FEATURES, eligible, encode
    from train import MODEL, predict
    raw = (MODEL/"v1.json").read_bytes()
    model = json.loads(raw)
    w = {k: np.asarray(v) for k, v in model["weights"].items()}
    ids = [FEATURES.index(k) for k in ("same_host", "same_ip", "same_digest",
                                       "same_subject", "focus")]

    def cohort(seed):
        rows = [challenge.case(g, j, seed=seed)
                for g in (*challenge.STRATA, challenge.CONTRACT)
                for j in range(256 if g == challenge.CONTRACT else 400)]
        x = np.stack([encode(r["observations"]) for r in rows])
        legal = np.array([eligible(r["observations"][-1]) for r in rows])
        return rows, x, legal

    def describe(x):
        count = x[..., :7].sum((1, 2, 3))
        related = x[..., ids].any(-1).sum((1, 2))
        return np.column_stack((np.ones(len(x)), count, related, count-related,
                                x[..., ids].sum((1, 2))))

    def run(x, mask, mode):
        if mode != "bundled":
            if mode == "learned":
                which = (describe(x)@gate).argmax(1)
            else:
                which = np.full(len(x), mode)
            keep = np.where((which == 2)[:, None, None], x[..., -1] > 0,
                            (which == 0)[:, None, None] | x[..., ids].any(-1))
            x = x*keep[..., None]
        return predict(forward(x, w)[0], mask, model["threshold"])

    def correct(rows, a):
        return np.array([ACTIONS[i] in row["desired"] for i, row in zip(a, rows, strict=True)])

    train, x, mask = cohort(781901)
    gains = np.column_stack([correct(train, run(x, mask, i)) for i in range(3)]).astype(float)
    gate = fit_gain(describe(x), gains-gains[:, :1])
    rows, x, mask = cohort(781902)
    base = run(x, mask, "bundled")
    if not np.array_equal(base, run(x, mask, 0)):
        raise ValueError("identity mismatch")
    results = {}
    for mode, name in (("bundled", "bundled"), (1, "related"), (2, "current"), ("learned", "learned")):
        a = run(x, mask, mode)
        stats = challenge.score(rows, [ACTIONS[i] for i in a])
        if stats["unsupported"]:
            raise ValueError("unsupported")
        def once(i):
            b = run(x[i:i+1], mask[i:i+1], mode)
            if a[i] != b[0]:
                raise ValueError("online mismatch")
        results[name] = dict(**stats, n=len(a), hits=int(correct(rows, a).sum()),
                             changed=int((a != base).sum()), **timing(once, len(a)))
    return dict(hash=hashlib.sha256(raw).hexdigest(), weights=gate.tolist(), results=results,
                routes=np.bincount((describe(x)@gate).argmax(1), minlength=3).tolist())


def fields(candidates, mode, gate=None):
    if not candidates:
        return None, 0
    if mode == 0 or len(candidates) == 1:
        return max(candidates, key=lambda p: p["score"])["candidate_id"], 0
    local = np.array([p["score"] for p in candidates])
    if mode == "learned":
        mode = int((descriptor(local)@gate).argmax())
    if mode == 0:
        return candidates[local.argmax()]["candidate_id"], 0
    columns = [set(p["fields"]) for p in candidates]
    edges = np.array([[bool(a & b) for b in columns] for a in columns], dtype=float)
    group = (edges@local+local)/(1+edges.sum(1)) if mode == 2 else (
        (edges@local) / edges.sum(1).clip(min=1))
    return candidates[group.argmax()]["candidate_id"], mode


def descriptor(scores):
    best = np.sort(scores)
    return np.array([1., len(scores), best[-1], best[-1]-best[-2], best.std()])


def studio(trainer):
    sys.path[:0] = [str(TOOLS/"dataset-scenarios"), str(TOOLS/"dataset-evaluation")]
    import compare_sampled as real
    import encode_policy as policy
    import sealed_panel_report as panel
    import truth

    def collect(start, count):
        output = []
        for offset in range(0, count, 10):
            cases = []
            if start is None:
                payload = list(real.snapshots()[0].values())
            else:
                payload = []
                for idx in range(start+offset, start+min(count, offset+10)):
                    case = panel.sealed_scenario(idx)
                    cases.append(case)
                    payload.append(dict(id=idx, fields=case.columns,
                                        rows=[list(map(str, r)) for r in case.rows()]))
            records = panel._replay(trainer, real.BUNDLED, [json.dumps(t) for t in payload],
                                    [t["id"] for t in payload])
            for i, record in enumerate(records):
                table, grades = payload[i], {}
                if cases:
                    case = cases[i]
                    roles = {k:v for k, _, v in case.fields}
                    facts = truth.answer(case, table["rows"])
                    expected = {k:policy.expected_roles(k, roles, facts) for k in policy.LENSES}
                admitted = []
                for p in record["candidates"]:
                    if p["score"] is None:
                        continue
                    admitted.append({k:p[k] for k in ("score", "fields", "candidate_id", "primary")})
                    valid = cases and expected[p["lens"]] is not None and (
                        panel.parse_candidate_roles(p, table["fields"]) == expected[p["lens"]])
                    grades[p["candidate_id"]] = ("failed" if not p["verified"] else
                        "ungraded" if not cases else "hit" if valid else "wrong_roles")
                for key in ("primary", "expanded"):
                    admitted_arm = [p for p in admitted if p["primary"] or key=="expanded"]
                    chosen = fields(admitted_arm, 0)[0]
                    if chosen != (record[key] or {}).get("candidate_id"):
                        raise ValueError("Rust parity mismatch")
                    output.append((key, admitted_arm, grades, chosen))
        return output

    train = collect(71000, 800)
    test = {"synthetic":collect(73000, 800), "public":collect(None, 7)}
    result = {"model":real.digest(real.BUNDLED)}
    for key in ("primary", "expanded"):
        design, gains = [], []
        for budget, c, labels, _ in train:
            if budget != key or len(c)<2:
                continue
            design.append(descriptor([p["score"] for p in c]))
            gains.append([float(labels[fields(c, m)[0]]=="hit") for m in range(3)])
        x = np.array(design).reshape(-1, 5)
        y = np.array(gains).reshape(-1, 3)
        gate = fit_gain(x, y-y[:, :1])
        result[key] = dict(train_alternatives=len(x), train_contrasts=int(np.ptp(y,axis=1).sum()),
                           weights=gate.tolist())
        for source, data in test.items():
            cases = [(c, labels, base) for k,c,labels,base in data if k==key]
            report = {}
            for m, name in ((0, "bundled"), (1, "shared"), (2, "mixed"), ("learned", "learned")):
                counts, routes = Counter(), Counter()
                for c, labels, base in cases:
                    selected, graph = fields(c, m, gate)
                    counts[labels.get(selected,"abstain")] += 1
                    counts["changed"] += int(selected != base)
                    routes[graph] += 1
                report[name] = dict(counts=counts, routes=routes,
                                    **timing(lambda i: fields(cases[i][0], m, gate), len(cases)))
            result[key][source] = report
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("domain", choices=["vigil", "studio"])
    parser.add_argument("--trainer", type=Path)
    args = parser.parse_args()
    print(json.dumps(vigil() if args.domain == "vigil" else studio(args.trainer),
                     allow_nan=False, indent=2))
