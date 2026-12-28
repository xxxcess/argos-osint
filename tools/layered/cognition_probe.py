"""Execution signature and state reconstruction experiment on shifted sessions."""
import argparse
import json
from pathlib import Path
import sys

import numpy as np

from cognition_state import PANELS, PHASES, SIGNALS, collect, prepare

DIMS = (3, 5, 6, 8, 16, 32)


def fit_map(x, y, weight=None):
    a = np.column_stack([x, np.ones(len(x))])
    at = a.T if weight is None else a.T*weight
    return np.linalg.solve(at@a+np.eye(a.shape[1]), at@y)


def predict(x, w):
    return x@w[:-1]+w[-1]


def classify(a, b, train, test, field):
    y, truth = train[field], test[field]
    keep = y >= 0
    y = y[keep]
    support = np.bincount(y, minlength=3)
    if np.any(support == 0):
        raise ValueError("unobserved class")
    w = fit_map(a[keep], np.eye(3)[y], len(y)/(3*support[y]))
    ix = truth >= 0
    chosen = predict(b[ix], w).argmax(1)
    cm = np.bincount(3*truth[ix]+chosen, minlength=9).reshape(3, 3)
    f1 = 2*np.diag(cm)/np.maximum(1, cm.sum(0)+cm.sum(1))
    return dict(macro_f1=f1.mean(), accuracy=np.trace(cm)/cm.sum(), confusion=cm.tolist())


def score(train, test, x, y):
    mean = x.mean(0)
    scale = x.std(0).clip(min=1e-5)
    a, b = (x-mean)/scale, (y-mean)/scale
    decoded = predict(b, fit_map(a, train["raw"]))
    residual = np.square(test["raw"]-decoded).sum()
    total = np.square(test["raw"]-train["raw"].mean(0)).sum()
    return dict(reconstruction=1-residual/total, width=x.shape[1],
                **{key: classify(a, b, train, test, key) for key in ("phase", "next")})


def probe(train, test, seed):
    center = train["raw"].mean(0)
    x = (train["raw"]-center).astype(float)
    y = (test["raw"]-center).astype(float)
    _, basis = np.linalg.eigh(x.T@x)
    top = basis[:, ::-1][:, :max(DIMS)]
    pa, pb = x@top, y@top
    random = np.linalg.qr(np.random.default_rng(seed).normal(size=top.shape))[0]
    ra, rb = x@random, y@random
    results = {"full": score(train, test, x, y),
               "signals": score(train, test, train["cues"], test["cues"]),
               "clock": score(train, test, train["tick"][:, None], test["tick"][:, None])}
    for d in DIMS:
        results[f"pca{d}"] = score(train, test, pa[:, :d], pb[:, :d])
        results[f"random{d}"] = score(train, test, ra[:, :d], rb[:, :d])
    for j, name in enumerate(SIGNALS):
        keep = np.arange(6) != j
        results["without_"+name] = score(train, test, train["cues"][:, keep], test["cues"][:, keep])
    return results


def clips(task, train, held):
    # Select examples by observed action family for the recognition exercise.
    # Only one clip per session. Skip a non-opening phase until at least two steps.
    scale = np.quantile(np.c_[train["cues"], train["shift"]], [.02, .98], axis=0)
    visible = np.c_[held["cues"], held["shift"]]
    norms = np.clip((visible-scale[0])/(scale[1]-scale[0]).clip(min=1e-6), 0, 1)
    taken, out = set(), []
    for c in (1, 2, 0):
        count = 0
        for i in np.flatnonzero(held["phase"] == c):
            sid = int(held["session"][i])
            if sid in taken or (int(held["tick"][i]) == 0 and c != 0):
                continue
            taken.add(sid)
            steps = []
            for k in np.flatnonzero(held["session"] == sid):
                steps.append(dict(tick=int(held["tick"][k]), action=int(held["decision"][k]),
                                  phase=PHASES[task][held["phase"][k]],
                                  changed=bool(held["change"][k]), legal=int(held["count"][k]),
                                  signals=visible[k].tolist(), normalized=norms[k].round(5).tolist()))
            out.append(dict(session=sid, task=task, target=int(held["tick"][i]), steps=steps))
            count += 1
            if count == 6:
                break
    return dict(names=list(SIGNALS)+["refinement"], scale=scale.tolist(), clips=out)


def main(args):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]/"rl-pilot"))
    import train_rl as core
    args.out.mkdir(exist_ok=True, parents=True)
    for seed in core.FIT_SEEDS:
        for task in PHASES:
            actor, cut, forecast, train = prepare(core, task, seed, args.cache, args.prior)
            pieces = [collect(core, task, actor, cut, forecast, s, 1024, True) for s in PANELS]
            test = {k: np.concatenate([b[k] for b in pieces]) for k in pieces[0]}
            result = dict(seed=seed, task=task, n_train=len(train["phase"]), n_test=len(test["phase"]),
                          cutoff=cut, fingerprint=core.fingerprint(actor.p), forecast=forecast.tolist(),
                          classes=PHASES[task], metrics=probe(train, test, seed))
            if seed == core.FIT_SEEDS[0]:
                result["examples"] = clips(task, train, pieces[0])
            (args.out/f"{task}-{seed}.json").write_text(json.dumps(result, allow_nan=False)+"\n")
            print(task, seed, result["n_test"], flush=True)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("out", type=Path)
    p.add_argument("--cache", type=Path)
    p.add_argument("--prior", type=Path)
    main(p.parse_args())
