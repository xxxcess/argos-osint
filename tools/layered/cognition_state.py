"""Causal execution observer. All supervised targets are simulator decisions."""
from pathlib import Path

import numpy as np

from compare import calibrate, decide
from routing import fit
from topology_pilot import Topology

PANELS = (953401, 953402, 953403)
SIGNALS = ("activity", "direction", "focus", "ambiguity", "surprise", "stability")
PHASES = dict(workstation=["Inspect", "Verify", "Stop"],
              vigil=["Defer", "File alert", "Network alert"])


def weights(core, task, seed, cache, prior):
    if cache is None:
        w, _ = fit(core, task, seed)
    else:
        if prior is None:
            raise ValueError("cached fits require a fingerprint check")
        with np.load(Path(cache)/f"{task}-{seed}.npz", allow_pickle=False) as f:
            w = dict(f)
    if prior is not None:
        import json
        refs = json.loads((Path(prior)/(task+".json")).read_text())
        if {r["fingerprint"] for r in refs if r["seed"] == seed} != {core.fingerprint(w)}:
            raise ValueError("weight mismatch")
    return w


def family(vigil, action):
    return (action+1)//2 if vigil else action//5


def rms(x):
    return np.sqrt(np.mean(x*x, axis=(1, 2)))


def observe(actor, z, h, prev, early, threshold, forecast):
    """No refined scores, external labels, future windows or next actions."""
    energy = (h*h).sum(2)
    focus = energy.max(1)/(energy.sum(1)+1e-8)
    # Direction compares the early head's two groups before legal masking.
    # Masking is used separately to measure competition among legal actions.
    read = actor.linear(h, "early")
    axis = read.max(2 if actor.vigil else 1)
    direction = np.tanh((axis[:, 1]-axis[:, 0])*.5)
    legal = early.copy()
    if actor.vigil:
        legal[:, 0] += threshold
    two = np.partition(legal, -2, axis=1)[:, -2:]
    ambiguity = 1/(1+two[:, 1]-two[:, 0])
    old = np.zeros_like(h) if prev is None else prev
    predicted = old @ forecast[:-1]+forecast[-1]
    return np.column_stack([rms(z), direction, focus, ambiguity, rms(z-predicted),
                            1/(1+rms(h-old))])


def step(actor, x, m, old, cut):
    z, h, _, early = actor.direct(x, m, old)
    full = early+actor.refine(z, h)
    full[~m] = -1.e9
    a = decide(full, m, cut)
    return z, h, early, full, a


def predict_next(core, task, seed, actor, cut):
    """Train a shared linear one-step forecast per node, including the cold start."""
    env = core.make(task, 918000+seed, 1024, False)
    x, m = env.reset()
    old = None
    lhs, rhs = np.eye(17), np.zeros((17, 16))
    for _ in range(env.horizon):
        z, h, _, _, a = step(actor, x, m, old, cut)
        active = m.sum(1) > 1
        prev = (old if old is not None else np.zeros_like(h))[active].reshape(-1, 16)
        design = np.column_stack((prev, np.ones(len(prev))))
        lhs += design.T @ design
        rhs += design.T @ z[active].reshape(-1, 16)
        x, m, *_ = env.step(a)
        old = h
    return np.linalg.solve(lhs, rhs).astype(np.float32)


def collect(core, task, actor, cut, forecast, seed, n, test):
    """Follow the full policy. Compute alternate first choices before stepping."""
    env = core.make(task, seed, n, test)
    x, m = env.reset()
    old = None
    chunks = []
    for j in range(env.horizon):
        use = m.sum(1) > 1
        z, h, early, full, a = step(actor, x, m, old, cut)
        cues = observe(actor, z, h, old, early, cut, forecast)
        plain = decide(early, m, cut)
        raw = np.concatenate([z.reshape(n, -1), h.reshape(n, -1)], axis=1)
        effect = np.sqrt(np.sum(np.where(m, (full-early)**2, 0), axis=1)/m.sum(1))
        choices = m.sum(1)
        chunks.append(dict(raw=raw[use], cues=cues[use], decision=a[use],
                           change=(plain != a)[use], phase=family(actor.vigil, a[use]),
                           session=np.flatnonzero(use), tick=np.full(use.sum(), j),
                           count=choices[use], shift=effect[use]))
        x, m, *_ = env.step(a)
        old = h
    rows = {k: np.concatenate([r[k] for r in chunks]) for k in chunks[0]}
    order = np.lexsort((rows["tick"], rows["session"]))
    rows = {k: a[order] for k, a in rows.items()}
    following = np.r_[np.diff(rows["session"]) == 0, False]
    rows["next"] = np.where(following, np.roll(rows["phase"], -1), -1)
    if not env.done.all():
        raise AssertionError("incomplete trajectory")
    return rows


def prepare(core, task, seed, cache, prior):
    w = weights(core, task, seed, cache, prior)
    actor = Topology(task, w)
    from routing import Routed
    cut = calibrate(core, Routed(task, w, "always")) if actor.vigil else None
    forecast = predict_next(core, task, seed, actor, cut)
    train = collect(core, task, actor, cut, forecast, 919000+seed, 2048, False)
    return actor, cut, forecast, train
