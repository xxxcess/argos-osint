"""Choose a local exit, a single emitter or full graph before message passing."""
import numpy as np

from compact import sigmoid, silu
from parallel_pilot import Parallel
from routing import Routed, fit, features


class Topology(Routed):
    def __init__(self, task, weights, gate=None):
        super().__init__(task, weights, "always")
        self.gate = gate

    def reset_counts(self):
        super().reset_counts()
        self.routes = np.zeros(3, dtype=np.int64)

    def counts(self):
        return dict(**super().counts(), routes=self.routes.tolist(),
                    directed_messages=int((self.routes[1]+self.n*self.routes[2])*(self.n-1)))

    def hub(self, z, h):
        # One emitter per session. Compute one projection, never the full n by n attention.
        row = np.arange(len(h))
        center = (h*h).sum(-1).argmax(1)
        source = h[row, center][:, None]
        strength = sigmoid((source*h).sum(-1, keepdims=True) / h.shape[-1]**.5)
        strength[row, center] = 0.
        context = z + strength * (source @ self.p["message.weight"].T) / (self.n-1)
        hidden = silu(self.linear(np.concatenate((context, h), -1), "local.0"))
        return self.order(self.linear(hidden, "local.2"), self.linear(context.mean(1), "stop"))

    def direct(self, x, mask, state):
        z = self.encode(x)
        h = self.memory(z, state)
        pool = h.mean(1)
        local = self.order(self.linear(h, "early"),
                           self.linear(pool, "early_stop") + (4. if self.vigil else 0.))
        local[~mask] = -1e9
        return z, h, pool, local

    def __call__(self, x, mask, state):
        z, h, pool, local = self.direct(x, mask, state)
        active = mask.sum(1) > 1
        if not active.any():
            return local, h
        if self.gate is None:
            route = np.ones(len(x), dtype=int)
        else:
            route = (features(local, mask, pool) @ self.gate).argmax(1)
        self.active += int(active.sum())
        # Retain the calibrated Studio near-tie and STOP safety net.
        if not self.vigil:
            two = np.partition(local, -2, axis=1)[:, -2:]
            limit = self.p["studio_margins"][local.argmax(1)//5]
            route[two[:, 1]-two[:, 0] <= limit] = 2
        for i, decoder in ((1, self.hub), (2, self.refine)):
            ix = active & (route == i)
            if ix.any():
                local[ix] += decoder(z[ix], h[ix])
        local[~mask] = -1e9
        if not self.vigil:
            # A sparse residual must not introduce a new premature STOP.
            retry = active & (route == 1) & (local.argmax(1) == 10)
            if retry.any():
                local[retry] -= self.hub(z[retry], h[retry])
                local[retry] += self.refine(z[retry], h[retry])
                local[~mask] = -1e9
                route[retry] = 2
        self.selected += int((active & (route != 0)).sum())
        self.routes += np.bincount(route[active], minlength=3)
        return local, h


def train_router(core, task, seed, actor):
    # Labels come only from a separate unshifted training population.
    env = core.make(task, 680000+seed, 2048, False)
    if env.test:
        raise ValueError("selector fitting requires training episodes")
    x, mask = env.reset()
    state, inputs, targets = None, [], []
    for _ in range(env.horizon):
        z, state, pool, early = actor.direct(x, mask, state)
        use = ~env.done & (mask.sum(1) > 1)
        target = env.oracle_action()
        full = early + actor.refine(z, state)
        if use.any():
            inputs.append(features(early[use], mask[use], pool[use]))
            logits = np.stack((early, early+actor.hub(z, state), full), axis=1)[use]
            logits = np.where(mask[use, None, :], logits, -np.inf)
            label = np.take_along_axis(logits, target[use, None, None], axis=2)[..., 0]
            utility = label - np.logaddexp.reduce(logits, axis=2)
            targets.append(utility - utility[:, :1])
        # Continue surveillance to cover later steps. Studio uses the full model.
        action = np.zeros(env.n, dtype=int) if actor.vigil else np.where(mask, full, -np.inf).argmax(1)
        x, mask, *_ = env.step(action)
    design, y = np.concatenate(inputs), np.concatenate(targets)
    gate = np.linalg.solve(design.T @ design + np.eye(design.shape[1]), design.T @ y)
    if not np.isfinite(gate).all():
        raise ValueError("invalid utility estimator")
    return gate, len(y)


def suite(core, task, seed):
    weights, _ = fit(core, task, seed)
    hub = Topology(task, weights)
    gate, count = train_router(core, task, seed, hub)
    actors = dict(selective=Routed(task, weights, "selective"),
                  parallel=Parallel(task, weights, "parallel"),
                  light=Routed(task, weights, "light"), always=Routed(task, weights, "always"),
                  hub_guarded=hub, learned=Topology(task, weights, gate))
    return actors, weights, dict(n=count, seed=680000+seed, coefficients=gate.tolist())
