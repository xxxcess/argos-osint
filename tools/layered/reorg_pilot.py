"""Selective session rewiring with a frozen, training-only advantage table."""
from pathlib import Path

import numpy as np

from compare import calibrate, decide
from routing import Routed, fit
from topology_pilot import Topology, train_router

# Gain is the fraction of training teacher decisions recovered, net of regressions.
# Prices are decision-quality units, not estimates of hardware latency.
ROUTES = ("local", "hub", "dense")
PRICES = np.array([0., .004, .004])
SWITCH = np.array([.002, .010, .010])
BINS = 32


def context(actor, q, x, cut):
    """Coarse margin, channel coverage or task phase. No future observations."""
    if actor.vigil:
        margin = q[:, 1:].max(1)-q[:, 0]-cut
        bucket = np.searchsorted([-4., -2., -1., -.5, 0., .5, 1.5], margin)
        return bucket+8*(x[:, 8]+2*x[:, 9]).astype(int), np.zeros(len(q), bool)
    values = np.partition(q, -2, axis=1)
    gap = values[:, -1]-values[:, -2]
    phase = q.argmax(1)//5
    forced = gap <= actor.p["studio_margins"][phase]
    return 8*phase+np.searchsorted([.25, .5, 1., 1.5, 2., 3., 5.], gap), forced


def train_table(core, task, seed, actor):
    # A shared provisional cut isolates scoring differences during supervision.
    # Recalibrate each assembled policy separately before measuring it.
    cut = calibrate(core, Routed(task, actor.p, "selective")) if actor.vigil else None
    env = core.make(task, 816000+seed, 4096, False)
    if env.test:
        raise ValueError("training fold required")
    state = None
    x, legal = env.reset()
    n = np.zeros(BINS, dtype=int)
    gain = np.zeros((BINS, len(ROUTES)))
    contrasts = 0
    for _ in range(env.horizon):
        z, state, _, direct = actor.direct(x, legal, state)
        bucket, forced = context(actor, direct, x, cut)
        use = (legal.sum(1) > 1) & ~forced
        choices = np.column_stack([decide(q, legal, cut) for q in (
            direct, direct+actor.hub(z, state), direct+actor.refine(z, state))])
        if not actor.vigil:
            stop = choices[:, 1] == 10
            choices[stop, 1] = choices[stop, 2]
        match = (choices == env.oracle_action()[:, None]).astype(float)
        contrasts += int((use & (np.ptp(match, axis=1) != 0)).sum())
        np.add.at(n, bucket[use], 1)
        np.add.at(gain, bucket[use], (match-match[:, :1])[use])
        action = np.zeros(env.n, dtype=int) if actor.vigil else choices[:, 2]
        x, legal, *_ = env.step(action)
    # 32 zero-advantage pseudo-observations prevent one lucky example from
    # becoming a reliable estimate. No support means prefer the cheap exit.
    table = gain/(n[:, None]+32)-PRICES
    return table, cut, dict(training_seed=816000+seed, rows=n.tolist(), contrasts=contrasts,
                            values=table.tolist(), reference_cut=cut)


def select(table, bucket, previous, mode):
    if previous is None:
        return table[bucket].argmax(1)
    policy, last, age = previous
    if mode == "opening":
        return policy
    if mode == "rescore":
        return table[bucket].argmax(1)
    reconsider = (bucket != last) & (age >= 2)
    if not reconsider.any():
        return policy
    ix = np.flatnonzero(reconsider)
    values = table[bucket[ix]]
    best = values.argmax(1)
    delta = values[np.arange(len(ix)), best]-values[np.arange(len(ix)), policy[ix]]
    accept = delta > SWITCH[best]
    result = policy.copy()
    result[ix[accept]] = best[accept]
    return result


class Session(Topology):
    """Separate intended route, executed route and recurrent state per session."""
    def __init__(self, task, weights, table, cut, mode):
        if mode not in ("opening", "rescore", "reorganize"):
            raise ValueError(mode)
        super().__init__(task, weights)
        self.table, self.cut, self.policy = table, cut, mode
        self.record = True

    def reset_counts(self):
        super().reset_counts()
        self.switches = self.later = self.guards = self.started = 0
        self.candidates = 0

    def counts(self):
        return dict(routes=dict(zip(ROUTES, self.routes.tolist())), later=self.later,
                    switches=self.switches, overrides=self.guards, openings=self.started,
                    reconsidered=self.candidates)

    def __call__(self, x, mask, state):
        z, h, _, q = self.direct(x, mask, None if state is None else state[0])
        active = mask.sum(1) > 1
        bucket, forced = context(self, q, x, self.cut)
        old = None if state is None else state[1]
        choice = select(self.table, bucket, old, self.policy)
        if old is None:
            age = np.ones(len(x), int)
            last = bucket
            if self.record:
                self.started += int(active.sum())
        else:
            prev, marker, duration = old
            candidate = active & (duration >= 2) & (bucket != marker)
            # An override uses the mandatory full check for this step only.
            # Leave the underlying plan and its pending evidence intact.
            change = active & ~forced & (choice != prev)
            choice = np.where(change, choice, prev)
            last = np.where(candidate & ~forced, bucket, marker)
            age = np.where(change, 1, duration+active)
            if self.record:
                self.later += int(active.sum())
                self.switches += int(change.sum())
                self.candidates += int((candidate & ~forced).sum()) if self.policy == "reorganize" else (
                    int(active.sum()) if self.policy == "rescore" else 0)
        effective = np.where(forced, 2, choice)
        hub = active & (effective == 1)
        if hub.any():
            proposal = q[hub]+self.hub(z[hub], h[hub])
            proposal[~mask[hub]] = -1e9
            ids = np.flatnonzero(hub)
            keep = np.ones(len(ids), bool) if self.vigil else proposal.argmax(1) != 10
            q[ids[keep]] = proposal[keep]
            effective[ids[~keep]] = 2
        full = active & (effective == 2)
        if full.any():
            q[full] += self.refine(z[full], h[full])
        q[~mask] = -1e9
        if self.record:
            self.guards += int((active & (effective != choice)).sum())
            self.routes += np.bincount(effective[active], minlength=3)
        return q, (h, (choice, last, age))


def suite(core, task, seed, cache=None):
    if cache is None:
        weights, _ = fit(core, task, seed)
    else:
        with np.load(Path(cache)/f"{task}-{seed}.npz", allow_pickle=False) as w:
            weights = dict(w)
    actor = Topology(task, weights)
    gate, _ = train_router(core, task, seed, actor)
    table, cut, info = train_table(core, task, seed, actor)
    actors = dict(selective=Routed(task, weights, "selective"),
                  local=Routed(task, weights, "light"), dense=Routed(task, weights, "always"),
                  hub=actor, repeated=Topology(task, weights, gate))
    for mode in ("opening", "rescore", "reorganize"):
        actors[mode] = Session(task, weights, table, cut, mode)
    return actors, weights, info
