"""Export one deterministic example per pilot. Labels never affect route choice."""
import argparse
import json
from pathlib import Path
import sys

import numpy as np

from compare import decide
from reorg_eval import PANELS
from reorg_pilot import ROUTES, Session, context
from routing import fit


def trace(core, out, task, cache):
    seed = 31
    records = json.loads((out/(task+".json")).read_text())
    params = next(r for r in records if r["seed"] == seed and r["arm"] == "reorganize")
    if cache:
        with np.load(cache/f"{task}-{seed}.npz", allow_pickle=False) as saved:
            w = dict(saved)
    else:
        w, _ = fit(core, task, seed)
    if core.fingerprint(w) != params["fingerprint"]:
        raise ValueError("wrong actor")
    train = params["training"]
    values = np.array(train["values"])
    actor = Session(task, w, values, train["reference_cut"], "reorganize")
    env = core.make(task, PANELS[0], 1024, True)
    x, m = env.reset()
    state, series = None, [[] for _ in range(env.n)]
    for j in range(env.horizon):
        z, hidden, _, early = actor.direct(x, m, None if state is None else state[0])
        bucket, forced = context(actor, early, x, actor.cut)
        old = state[1][0] if state else None
        q, state = actor(x, m, state)
        action = decide(q, m, params["cutoff"])
        for i in np.flatnonzero(m.sum(1)>1):
            prior = None if old is None else ROUTES[old[i]]
            graph = ROUTES[state[1][0][i]]
            physical = "dense" if forced[i] else graph
            if task == "workstation" and physical == "hub":
                raise ValueError("export requires separate post-hub STOP audit")
            series[i].append(dict(step=j+1, graph=graph, executed=physical,
                                  previous_graph=prior, override=bool(forced[i] and graph != physical),
                                  changed=prior is not None and graph != prior,
                                  action=int(action[i]), legal=int(m[i].sum()),
                                  estimates=values[bucket[i]].tolist(), context=int(bucket[i])))
        x, m, *_ = env.step(action)
    def qualifies(events):
        return any(e["changed"] for e in events) if task == "vigil" else (
            len(events) >= 4 and any(e["override"] for e in events))
    i = next((k for k, v in enumerate(series) if qualifies(v)), 0)
    return dict(task=task, fit=seed, panel=PANELS[0], session=i, steps=series[i])


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("folder", type=Path)
    p.add_argument("--cache", type=Path)
    args = p.parse_args()
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]/"rl-pilot"))
    import train_rl as core
    result = [trace(core, args.folder, t, args.cache) for t in ("workstation", "vigil")]
    (args.folder/"trace.json").write_text(json.dumps(result, indent=2, allow_nan=False)+"\n")
