"""Offline adapters for the checked-in sampled v1 and Vigil v1 action models."""
import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import sys

import numpy as np

from primitives import combine

TOOLS = Path(__file__).resolve().parents[1]


def vigil():
    sys.path.insert(0, str(TOOLS / "watch-trainer"))
    import challenge
    from network import forward
    from scenarios import ACTIONS, FEATURES, eligible, encode
    from train import MODEL, predict
    raw = (MODEL / "v1.json").read_bytes()
    artifact = json.loads(raw)
    w = {k: np.array(v) for k, v in artifact["weights"].items()}
    report = {"model_sha256": hashlib.sha256(raw).hexdigest()}
    for seed in (challenge.SEED, 76832123):
        rows = [challenge.case(g, j, seed=seed)
                for g in (*challenge.STRATA, challenge.CONTRACT)
                for j in range(256 if g == challenge.CONTRACT else 400)]
        events = [r["observations"] for r in rows]
        mask = np.array([eligible(e[-1]) for e in events])
        x = np.stack([encode(e) for e in events])
        # Preserve bucket and slot limits. The narrower view isolates direct
        # relations to the focus. Neither path receives omitted observations.
        ids = [FEATURES.index(k) for k in ("same_host", "same_ip", "same_digest",
                                         "same_subject", "focus")]
        focused = x * x[..., ids].any(-1, keepdims=True)
        group = forward(x, w)[0]
        local = forward(focused, w)[0]
        outputs = {"bundled": group, "local": local, "equal": (group+local)/2,
                   "parallel": combine(local, group, mask).scores}
        panel = {}
        choices = {}
        for arm, scores in outputs.items():
            a = predict(scores, mask, artifact["threshold"])
            choices[arm] = a
            names = [ACTIONS[k] for k in a]
            result = challenge.score(rows, names)
            if result["unsupported"]:
                raise ValueError("unsupported action")
            result["acceptable"] = sum(name in row["desired"]
                                       for row, name in zip(rows, names, strict=True))
            result["changed"] = int((a != choices["bundled"]).sum())
            panel[arm] = result
        report[str(seed)] = {"sessions": len(rows), "results": panel}
    return report


def select(candidates, cutoff):
    # The Rust audit only exposes passing scores. Keep its veto. Context is
    # the mean of margins for other admitted proposals sharing a field.
    if not candidates:
        return dict.fromkeys(("bundled", "group", "parallel"))
    local = np.array([p["score"] for p in candidates], dtype=np.float64)
    fields = [set(p["fields"]) for p in candidates]
    edges = np.array([[i != j and bool(a & b) for j, b in enumerate(fields)]
                      for i, a in enumerate(fields)], dtype=float)
    support = edges.sum(1)
    group = (local + edges @ local) / (1 + support)
    mixed = combine(local-cutoff, group-cutoff, np.ones(len(local), bool)).scores
    return {arm: candidates[scores.argmax()]["candidate_id"] for arm, scores in
            (("bundled", local), ("group", group), ("parallel", mixed))}


def studio(trainer, count):
    sys.path[:0] = [str(TOOLS / "dataset-scenarios"), str(TOOLS / "dataset-evaluation")]
    import compare_sampled as real
    import encode_policy as policy
    import sealed_panel_report as panel
    import truth
    cutoff = json.loads(real.BUNDLED.read_bytes())["threshold"]
    tables, _ = real.snapshots()
    result = {}
    for source in ("public", "synthetic"):
        rows = []
        for start in range(0, len(tables) if source == "public" else count, 10):
            cases = []
            payload = []
            if source == "public":
                payload = list(tables.values())[start:start+10]
            else:
                for idx in range(start, min(start+10, count)):
                    case = panel.sealed_scenario(62400+idx)
                    cases.append(case)
                    payload.append(dict(id=62400+idx,
                                        fields=case.columns, rows=[list(map(str,r)) for r in case.rows()]))
            audit = panel._replay(trainer, real.BUNDLED, [json.dumps(t) for t in payload],
                                  [t["id"] for t in payload])
            for j, (table, observed) in enumerate(zip(payload, audit, strict=True)):
                choices = {}
                for budget in ("primary", "expanded"):
                    passing = [{k: p[k] for k in ("candidate_id", "fields", "score")}
                               for p in observed["candidates"]
                               if p["score"] is not None and (p["primary"] or budget == "expanded")]
                    picks = select(passing, cutoff)
                    if picks["bundled"] != (observed[budget] or {}).get("candidate_id"):
                        raise ValueError("Rust parity mismatch")
                    choices[budget] = picks
                if cases:
                    case = cases[j]
                    roles = {k: v for k, _, v in case.fields}
                    facts = truth.answer(case, table["rows"])
                    expected = {k: policy.expected_roles(k, roles, facts) for k in policy.LENSES}
                by_id = {p["candidate_id"]: p for p in observed["candidates"]}
                for budget, picks in choices.items():
                    for arm, picked in picks.items():
                        p = by_id.get(picked)
                        if p is None:
                            outcome = "abstain"
                        elif not p["verified"]:
                            outcome = "failed"
                        elif not cases:
                            outcome = "ungraded"
                        elif (expected[p["lens"]] is not None and
                              panel.parse_candidate_roles(p, table["fields"]) == expected[p["lens"]]):
                            outcome = "hit"
                        else:
                            outcome = "wrong_roles"
                        rows.append((budget, arm, outcome, picked != picks["bundled"]))
        result[source] = {
            budget: {arm: dict(Counter(r[2] for r in rows if r[:2] == (budget, arm)),
                               changed=sum(r[3] for r in rows if r[:2] == (budget, arm)))
                     for arm in ("bundled", "group", "parallel")}
            for budget in ("primary", "expanded")}
    return {"model_sha256": real.digest(real.BUNDLED), **result}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("domain", choices=["vigil", "studio"])
    parser.add_argument("--trainer", type=Path)
    parser.add_argument("--count", type=int, default=800)
    args = parser.parse_args()
    if args.domain == "studio" and not args.trainer:
        parser.error("studio requires --trainer")
    out = vigil() if args.domain == "vigil" else studio(args.trainer, args.count)
    print(json.dumps(out, indent=2, allow_nan=False))
