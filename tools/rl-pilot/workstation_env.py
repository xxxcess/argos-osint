"""Headless, synthetic sequential Workstation exploration benchmark.

An episode generates a numeric table with timestamps, repeated IDs, group
labels, five independent analytical signals, and a hidden injection mask.
The learner sees factual sample summaries, budgets, and legal operations.
Verification tests use full-table evidence plus injection truth as a synthetic
oracle. This is not a production Studio verifier or real-data qualification.
"""
import numpy as np

LENSES = ("pulse_shift", "resolve_repeated_key", "ensemble_group",
          "sentinel_missing", "sentinel_spike")
N_LENSES = len(LENSES)
ACTIONS = tuple("inspect_" + s for s in LENSES) + tuple(
    "verify_" + s for s in LENSES) + ("stop",)


def _groups(values, keys, k):
    """Variance reduction excluding singleton-group optimism; sample evidence only."""
    n, size = values.shape
    idx = (np.arange(n)[:, None] * k + keys).ravel()
    count = np.bincount(idx, minlength=n*k).reshape(n, k)
    sums = np.bincount(idx, weights=values.ravel(), minlength=n*k).reshape(n, k)
    sqs = np.bincount(idx, weights=(values * values).ravel(), minlength=n*k).reshape(n, k)
    within = (sqs - sums*sums/np.maximum(count, 1)).sum(axis=1)
    repeated = (count >= 2).sum(axis=1)
    degrees = size - (count > 0).sum(axis=1)
    mse = within / np.maximum(degrees, 1)
    total = np.var(values, axis=1) * size/max(1, size-1)
    score = np.where(degrees >= 2, np.clip(1-mse/np.maximum(total, 1.e-6), 0, 1), 0)
    return score, np.maximum(count - 1, 0).sum(axis=1)/size, repeated


def _summaries(fields):
    """Two features per lens calculated from selected rows, without labels."""
    t, v1, keys, v2, groups, v3, missing, v5 = fields
    sd = v1.std(axis=1) + 1.e-5
    early = t < .43
    late = t >= .57
    early_n, late_n = early.sum(1), late.sum(1)
    early_mean = (v1*early).sum(1)/np.maximum(1, early_n)
    late_mean = (v1*late).sum(1)/np.maximum(1, late_n)
    temporal = np.where((early_n >= 2) & (late_n >= 2),
                        abs(late_mean-early_mean)/sd, 0.)
    zt = t - t.mean(axis=1, keepdims=True)
    zv = v1 - v1.mean(axis=1, keepdims=True)
    corr = abs((zt*zv).mean(axis=1))/(zt.std(axis=1)*sd+1.e-6)
    link, repeated, _ = _groups(v2, keys, 28)
    group, group_repeated, _ = _groups(v3, groups, 4)
    med = np.median(v5, axis=1, keepdims=True)
    mad = np.median(abs(v5-med), axis=1, keepdims=True)*1.4826+1.e-4
    spike = abs(v5-med)/mad
    missing_rate = missing.mean(axis=1)
    # A coverage measure complements the signal. No label or cause is exposed.
    return np.stack((
        np.stack((temporal/2, corr), axis=1),
        np.stack((link, repeated), axis=1),
        np.stack((group, group_repeated), axis=1),
        np.stack((missing_rate/.25,
                  np.sqrt(missing_rate*(1.-missing_rate)/missing.shape[1])/.1), axis=1),
        np.stack(((spike > 3.5).mean(axis=1)/.08, spike.max(axis=1)/10), axis=1),
    ), axis=1).clip(0, 2).astype(np.float32)


def _sample_summaries(fields, order, coarse_k, detail_k):
    # Both samples use the same row order. Gather once and reuse the prefix.
    rows = np.arange(order.shape[0])[:, None]
    idx = order[:, :detail_k]
    sample = tuple(x[rows, idx] for x in fields)
    return _summaries(tuple(x[:, :coarse_k] for x in sample)), _summaries(sample)


class Workstation:
    """Batched partially observable exploration.

    Actions 0..4 gather a larger sample for one lens, 5..9 verify an inspected
    lens at a variable resource cost, and 10 stops. Inspecting costs one unit
    and never reveals the label. The latest detailed evidence is visible for
    one decision, so retaining older summaries requires model state.
    """
    n_actions = 11
    obs_dim = 40
    horizon = 6
    action_names = ACTIONS
    stop = 10

    def __init__(self, seed, n, test=False):
        self.n = int(n)
        self.test = bool(test)
        self.rng = np.random.default_rng(seed)

    def reset(self):
        n, r = self.n, self.rng
        rows = 192
        # Independent latent mechanisms, including legitimate empty and mixed
        # tables. Test cases have weaker effects and heavy-tailed controls.
        prevalence = np.array([.30, .30, .29, .22, .21])
        injected = r.random((n, N_LENSES)) < prevalence
        empty = r.random(n) < .14
        injected[empty] = False
        t = np.tile(np.arange(rows)/rows, (n,1))
        keys = r.integers(0, 28, (n, rows))
        groups = r.integers(0, 4, (n, rows))
        v1, v2, v3, v5 = (r.normal(size=(n, rows)) for _ in range(4))
        if self.test:
            # Evaluation uses fresh mechanisms and smaller initial evidence.
            v1 += .23*np.sin(t*17+r.uniform(0, 6.28, (n,1)))
            start = r.uniform(.35, .65, (n,1))
            v1 += injected[:,0,None]*r.uniform(1.0, 3.0, (n,1))*(t>start)
            v5 += .20*r.standard_t(5, size=(n,rows))
        else:
            mix = r.random((n,1)) < .50
            shape = np.where(mix, t, t>r.uniform(.35,.65,(n,1)))
            v1 += injected[:,0,None]*r.uniform(1.5,3.7,(n,1))*shape
        mapping = r.normal(size=(n,28))
        v2 += injected[:,1,None]*r.uniform(.85 if self.test else 1.1, 2.2, (n,1))*np.take_along_axis(mapping, keys, axis=1)
        gtarget = r.integers(0,4,(n,1))
        v3 += injected[:,2,None]*r.uniform(.8 if self.test else 1.2,2.9,(n,1))*(groups == gtarget)
        missing_rate = np.where(injected[:,3], r.uniform(.08 if self.test else .12,.26,n), r.uniform(0,.035,n))
        missing = r.random((n,rows)) < missing_rate[:,None]
        sp = r.random((n,rows)) < r.uniform(.025 if self.test else .035,.075,(n,1))
        v5 += injected[:,4,None]*sp*r.choice([-1,1],(n,rows))*r.uniform(4.5,9.0,(n,rows))
        fields = t, v1, keys, v2, groups, v3, missing, v5
        order = np.argsort(r.random((n,rows)),axis=1)
        coarse_k, detail_k = (22, 72) if self.test else (32, 96)
        self.coarse, self.detail = _sample_summaries(fields, order, coarse_k, detail_k)
        full = _summaries(fields)
        # A synthetic verifier considers the independently generated mechanism
        # and full-table effect. A sampled score alone cannot establish truth.
        effect_min = np.array([.22, .17, .045, .25, .16])
        self.truth = injected & (full[:,:,0] >= effect_min)
        self.cost = r.choice(np.array([1,2,3]),(n,5), p=[.3,.55,.15] if not self.test else [.25,.45,.30])
        self.initial_budget = r.integers(5, 9, size=n)
        self.budget = self.initial_budget.copy()
        self.steps = np.zeros(n, dtype=np.int32)
        self.spent = np.zeros(n, dtype=np.int32)
        self.operations = np.zeros(n, dtype=np.int32)
        self.inspected = np.zeros((n,5),dtype=bool)
        self.attempted = np.zeros((n,5),dtype=bool)
        self.verified = np.zeros((n,5),dtype=bool)
        self.done = np.zeros(n,dtype=bool)
        self.last_lens = np.full(n,-1,dtype=np.int32)
        self.return_ = np.zeros(n,dtype=np.float64)
        return self._observe()

    def _mask(self):
        active = ~self.done
        can_inspect = (~self.inspected & active[:,None] &
                       (self.budget[:,None]>=1+self.cost) &
                       (self.steps[:,None]<self.horizon-1))
        can_verify = (self.inspected & ~self.attempted & active[:,None] &
                      (self.budget[:,None] >= self.cost))
        return np.concatenate((can_inspect, can_verify, np.ones((self.n,1),dtype=bool)),axis=1)

    def _observe(self):
        idx = np.arange(self.n)
        latest = self.last_lens >= 0
        detailed = np.zeros((self.n,2),dtype=np.float32)
        detailed[latest] = self.detail[idx[latest], self.last_lens[latest]]
        onehot = np.zeros((self.n,5),dtype=np.float32)
        onehot[idx[latest], self.last_lens[latest]]=1
        x = np.concatenate((self.coarse.reshape(self.n,-1), detailed, onehot,
                            self.inspected, self.attempted, self.verified,
                            self.cost/3., self.budget[:,None]/8.,
                            self.steps[:,None]/self.horizon,
                            self.initial_budget[:,None]/8.),axis=1).astype(np.float32)
        assert x.shape[1] == self.obs_dim
        x[self.done]=0
        return x, self._mask()

    def oracle_action(self):
        """Deterministic privileged training teacher; evaluation never calls it."""
        if self.test:
            raise RuntimeError("oracle_action is training-only")
        mask = self._mask()
        a = np.full(self.n,self.stop,dtype=np.int64)
        # Choose true verification first, then least-cost true inspections.
        ready = mask[:,5:10] & self.truth
        unseen = mask[:,:5] & self.truth
        for possible, offset in ((unseen,0),(ready,5)):
            has = possible.any(axis=1)
            scores = np.where(possible,self.cost,100)
            a[has] = scores.argmin(axis=1)[has]+offset
        return a

    def step(self, action):
        action = np.asarray(action, dtype=np.int64)
        if action.shape != (self.n,):
            raise ValueError("action shape must be (n,)")
        if np.any((action < 0)|(action >= self.n_actions)):
            raise ValueError("action outside range")
        idx = np.arange(self.n)
        active = ~self.done
        if not self._mask()[idx[active],action[active]].all():
            raise ValueError("illegal active Workstation action")
        reward = np.zeros(self.n,dtype=np.float32)
        self.last_lens[:] = -1
        ins = active & (action < 5)
        ver = active & (action >= 5) & (action < 10)
        i, l = idx[ins], action[ins]
        self.inspected[i,l] = True
        self.last_lens[ins] = l
        self.spent[ins] += 1
        self.budget[ins] -= 1
        self.operations[ins] += 1
        reward[ins] -= .16
        i, l = idx[ver], action[ver]-5
        cost = self.cost[i,l]
        hit = self.truth[i,l]
        self.attempted[i,l] = True
        self.verified[i,l] = hit
        self.spent[ver] += cost
        self.budget[ver] -= cost
        self.operations[ver] += 1
        reward[ver] += np.where(hit, 2.8, -1.2) - .16*cost
        self.steps[active] += 1
        stop = active & (action == self.stop)
        self.done |= stop | (active & ((self.steps >= self.horizon) | (self.budget == 0)))
        # Finish when there are no remaining legal operations. Give a modest
        # terminal missed-finding penalty regardless of how the episode ends.
        no_more = active & ~self._mask()[:,:10].any(axis=1)
        self.done |= no_more
        ended = active & self.done
        missed = (self.truth & ~self.verified).sum(axis=1)
        reward[ended] += -.45*missed[ended] + .15*(missed[ended] == 0)
        self.return_ += reward
        x, mask = self._observe()
        return x, mask, reward, self.done.copy(), {}

    def metrics(self):
        y = self.truth
        tp = int(self.verified.sum())
        attempted = int(self.attempted.sum())
        support = int(y.sum())
        empty = ~y.any(axis=1)
        completeness = ~(y & ~self.verified).any(axis=1)
        recall = tp/max(1,support)
        precision = tp/max(1,attempted)
        return {
            "reward": float(self.return_.mean()),
            "recall": float(recall),
            "precision": float(precision),
            "f1": float(2*recall*precision/max(1.e-9,recall+precision)),
            "verified_findings": float(tp/self.n),
            "false_verifications": float((attempted-tp)/self.n),
            "operations": float(self.operations.mean()),
            "cost": float(self.spent.mean()),
            "complete": float(completeness.mean()),
            "empty_stop": float((self.operations[empty]==0).mean()) if empty.any() else 0.,
            "finished": float(self.done.mean()),
            "episodes": int(self.n),
            "supported_findings": support,
            "true_verifications": tp,
            "total_verifications": attempted,
        }
