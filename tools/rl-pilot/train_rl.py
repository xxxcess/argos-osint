"""Matched-budget supervised and deep Q-learning pilot (offline-safe simulations).

Each fit sees the same seeded episode schedule, equal rollout and gradient budgets.
No production checkpoints, runtime permissions, user data, or response actions.
"""
import os
for key in ("OPENBLAS_NUM_THREADS", "OMP_NUM_THREADS", "MKL_NUM_THREADS"):
    os.environ[key] = "1"
import argparse
import copy
import hashlib
import json
import time
from pathlib import Path
import numpy as np

ARMS = ("supervised_mlp", "supervised", "dqn", "recurrent_dqn", "hybrid")
GAMMA = 0.99
RETRACE_LAMBDA = 0.80
HUBER_DELTA = 12.0
TERM_FLOOR = 0.25
POLYAK_TAU = 0.05
MAX_REPLAY = 80
LR_MAX = 0.005
LR_MIN = 0.0005
WEIGHT_DECAY = 1e-4
WIDTH = 32
BATCH = 64
UPDATES = 4
FIT_SEEDS = (31, 47, 59, 71, 89)
TEST_COHORTS = (("nominal", 70701, False), ("shift_a", 80801, True), ("shift_b", 90901, True))


def fingerprint(arrays):
    """Identify the actual numerical cohort or fitted weights without exporting it."""
    digest = hashlib.sha256()
    for name, raw in sorted(arrays.items()):
        data = np.asarray(raw)
        data = np.ascontiguousarray(data.astype(data.dtype.newbyteorder("<"), copy=False))
        header = json.dumps([name, data.dtype.str, list(data.shape)]).encode("utf-8")
        digest.update(len(header).to_bytes(4, "big"))
        digest.update(header)
        digest.update(data.tobytes())
    return digest.hexdigest()


def cohort_fingerprint(env):
    names = (
        ("coarse", "detail", "truth", "cost", "initial_budget")
        if hasattr(env, "initial_budget")
        else ("frames", "kind", "onset", "coverage")
    )
    return fingerprint({name: getattr(env, name) for name in names})


def _sigmoid(x):
    return 1.0 / (1.0 + np.exp(-np.clip(x, -20.0, 20.0)))


def polyak_update(target, model, tau=POLYAK_TAU):
    for k in target.p:
        target.p[k] = (1.0 - tau) * target.p[k] + tau * model.p[k]


class Policy:
    """Exact parameter-matched Dueling Residual-Gated MLP or Diagonal RG-LRU.

    Both feed-forward and recurrent architectures share identical 2-layer
    non-linear capacity (dim -> 32 -> 32 -> Dueling Q), width 32, and exact
    parameter counts within a task:
      e[t] = tanh(x[t] W + b)
      a[t] = sigmoid(e[t] * ua + ba)
      recurrent: m[t] = a[t] * m[t-1] + (1 - a[t]) * e[t], u[t] = 0.5 * (e[t] + m[t])
      feed-forward: u[t] = e[t] * (0.5 + 0.5 * a[t])
      h[t] = 0.5 * (u[t] + tanh(u[t] V + dc))
      Q(s, a) = V(h[t]) + A(h[t], a) - mean_legal(A(h[t], .))
    """

    def __init__(self, dim, actions, recurrent, seed, total_steps=320):
        self.recurrent = recurrent
        self.actions = actions
        self.total_steps = total_steps
        r = np.random.default_rng(seed)

        def weight(i, j):
            return r.normal(0, np.sqrt(2.0 / (i + j)), (i, j)).astype(np.float32)

        self.p = dict(
            w=weight(dim, WIDTH),
            b=np.zeros(WIDTH, np.float32),
            ua=np.zeros(WIDTH, np.float32),
            ba=np.full(WIDTH, 0.8 if recurrent else 0.0, np.float32),
            v=weight(WIDTH, WIDTH),
            dc=np.zeros(WIDTH, np.float32),
            o=weight(WIDTH, actions) * 0.5,
            c=np.zeros(actions, np.float32),
            vo=weight(WIDTH, 1) * 0.5,
            vc=np.zeros(1, np.float32),
        )
        self.reset_optimizer()

    def reset_optimizer(self):
        self.m = {k: np.zeros_like(v) for k, v in self.p.items()}
        self.s = {k: np.zeros_like(v) for k, v in self.p.items()}
        self.i = 0

    def _dueling(self, h, mask=None):
        adv = h @ self.p["o"] + self.p["c"]
        val = h @ self.p["vo"] + self.p["vc"]
        if mask is not None:
            m = mask.astype(np.float32)
            cnt = np.maximum(1.0, m.sum(axis=-1, keepdims=True))
            mean_adv = (adv * m).sum(axis=-1, keepdims=True) / cnt
        else:
            mean_adv = adv.mean(axis=-1, keepdims=True)
        return val + (adv - mean_adv)

    def forward(self, x, mask=None):
        p = self.p
        e = np.tanh(x @ p["w"] + p["b"])
        a = _sigmoid(e * p["ua"] + p["ba"])
        if self.recurrent:
            mem = np.zeros((*x.shape[:2], WIDTH), np.float32)
            prev = np.zeros((x.shape[0], WIDTH), np.float32)
            for t in range(x.shape[1]):
                at = a[:, t]
                prev = at * prev + (1.0 - at) * e[:, t]
                mem[:, t] = prev
            u = 0.5 * (e + mem)
        else:
            mem = None
            u = e * (0.5 + 0.5 * a)
        c = np.tanh(u @ p["v"] + p["dc"])
        h = 0.5 * (u + c)
        return self._dueling(h, mask), (e, a, mem, u, c, h, mask)

    def online(self, x, previous, mask=None):
        p = self.p
        e = np.tanh(x @ p["w"] + p["b"])
        a = _sigmoid(e * p["ua"] + p["ba"])
        if self.recurrent:
            nxt = a * previous + (1.0 - a) * e
            u = 0.5 * (e + nxt)
        else:
            nxt = previous
            u = e * (0.5 + 0.5 * a)
        c = np.tanh(u @ p["v"] + p["dc"])
        h = 0.5 * (u + c)
        return self._dueling(h, mask), nxt

    def update(self, x, cache, delta, step_idx=None):
        p = self.p
        e, a, mem, u, c, h, mask = cache
        g = {k: np.zeros_like(v) for k, v in p.items()}

        def flat(arr):
            return arr.reshape(-1, arr.shape[-1])

        d_val = delta.sum(axis=-1, keepdims=True)
        if mask is not None:
            m = mask.astype(np.float32)
            cnt = np.maximum(1.0, m.sum(axis=-1, keepdims=True))
            d_adv = delta - (d_val / cnt) * m
        else:
            d_adv = delta - d_val / self.actions

        g["o"] = flat(h).T @ flat(d_adv)
        g["c"] = d_adv.sum(axis=(0, 1))
        g["vo"] = flat(h).T @ flat(d_val)
        g["vc"] = d_val.sum(axis=(0, 1))
        dh = d_adv @ p["o"].T + d_val @ p["vo"].T

        d_c = 0.5 * dh
        d_cpre = d_c * (1.0 - c * c)
        g["v"] = flat(u).T @ flat(d_cpre)
        g["dc"] = d_cpre.sum(axis=(0, 1))
        d_u = 0.5 * dh + d_cpre @ p["v"].T

        if self.recurrent:
            d_e = 0.5 * d_u
            d_mem_in = 0.5 * d_u
            back = np.zeros((x.shape[0], WIDTH), np.float32)
            d_a = np.zeros_like(a)
            for t in range(x.shape[1] - 1, -1, -1):
                dm = d_mem_in[:, t] + back
                prev = mem[:, t - 1] if t > 0 else np.zeros((x.shape[0], WIDTH), np.float32)
                at = a[:, t]
                d_a[:, t] = dm * (prev - e[:, t])
                d_e[:, t] += dm * (1.0 - at)
                back = dm * at
            d_apre = d_a * a * (1.0 - a)
            g["ua"] = (d_apre * e).sum(axis=(0, 1))
            g["ba"] = d_apre.sum(axis=(0, 1))
            d_e += d_apre * p["ua"]
        else:
            d_e = d_u * (0.5 + 0.5 * a)
            d_a = d_u * (0.5 * e)
            d_apre = d_a * a * (1.0 - a)
            g["ua"] = (d_apre * e).sum(axis=(0, 1))
            g["ba"] = d_apre.sum(axis=(0, 1))
            d_e += d_apre * p["ua"]

        d_epre = d_e * (1.0 - e * e)
        g["w"] = flat(x).T @ flat(d_epre)
        g["b"] = d_epre.sum(axis=(0, 1))

        # Gradient clipping and cosine AdamW, identical across arms.
        norm = np.sqrt(sum(np.square(v).sum() for v in g.values()))
        factor = min(1.0, 5.0 / max(float(norm), 1e-8))
        self.i += 1
        progress = (step_idx if step_idx is not None else self.i) / max(1, self.total_steps)
        lr = LR_MIN + 0.5 * (LR_MAX - LR_MIN) * (1.0 + np.cos(np.pi * min(1.0, progress)))
        for k in p:
            v = g[k] * factor
            self.m[k] = 0.9 * self.m[k] + 0.1 * v
            self.s[k] = 0.999 * self.s[k] + 0.001 * v * v
            step = (self.m[k] / (1.0 - 0.9 ** self.i)) / (
                np.sqrt(self.s[k] / (1.0 - 0.999 ** self.i)) + 1e-8
            )
            if p[k].ndim == 2:
                p[k] *= 1.0 - lr * WEIGHT_DECAY
            p[k] -= lr * step


def greedy(q, mask):
    if not mask.any(axis=-1).all():
        raise ValueError("empty action mask")
    return np.where(mask, q, -1e9).argmax(-1)


def rollout(env, model, rng, epsilon=0., expert_probability=0., labels=True):
    x, m = env.reset()
    cohort = cohort_fingerprint(env) if not labels else None
    x = np.asarray(x, dtype=np.float32)
    m = np.asarray(m, dtype=bool)
    n = len(x)
    h = np.zeros((n, WIDTH), np.float32)
    done = np.zeros(n, dtype=bool)
    data = {k: [] for k in ("x", "mask", "a", "oracle", "r", "done", "active")}
    data["x"].append(x.copy())
    data["mask"].append(m.copy())
    # For single-alert absorbing stopping tasks (action 0 = defer, 1..K = alert),
    # explore at the session level without label access so random alerts do not
    # terminate nearly all episodes before anomaly onset.
    session_explore = (
        epsilon > 0
        and hasattr(env, "action_names")
        and len(env.action_names) > 0
        and env.action_names[0] == "defer"
    )
    if session_explore:
        teacher_ep = (
            (rng.random(n) < expert_probability) if expert_probability > 0 else np.zeros(n, bool)
        )
        explore_ep = (rng.random(n) < epsilon) & ~teacher_ep
        alert_at = rng.integers(0, env.horizon, n)
        alert_at = np.where(rng.random(n) < 0.35, env.horizon, alert_at)
        alert_type = rng.integers(1, env.n_actions, n)
    for t in range(env.horizon):
        active = ~done
        q, h = model.online(x, h, m)
        act = greedy(q, m)
        if labels:
            oracle = np.asarray(env.oracle_action(), dtype=np.int64)
            assert oracle.shape == (n,) and m[np.arange(n), oracle].all()
        else:
            oracle = act
        if session_explore:
            act = np.where(explore_ep, np.where(t == alert_at, alert_type, 0), act)
            act = np.where(teacher_ep, oracle, act)
            act = np.where(done, 0, act)
        else:
            if epsilon > 0:
                rnd = greedy(rng.uniform(size=m.shape), m)
                act = np.where(rng.random(n) < epsilon, rnd, act)
            if expert_probability:
                act = np.where(rng.random(n) < expert_probability, oracle, act)
        assert m[np.arange(n), act].all()
        xx, mm, r, d, _info = env.step(act)
        xx = np.asarray(xx, dtype=np.float32)
        mm = np.asarray(mm, dtype=bool)
        d = np.asarray(d, dtype=bool)
        r = np.asarray(r, dtype=np.float32)
        assert not (done & ~d).any()
        assert np.isfinite(xx).all() and np.isfinite(r).all()
        assert (r[done] == 0).all()
        for k, v in (("a", act), ("oracle", oracle), ("r", r), ("done", d), ("active", active), ("x", xx), ("mask", mm)):
            data[k].append(v.copy())
        x, m, done = xx, mm, d
    assert done.all(), "environment did not end by horizon"
    metrics = env.metrics()
    if cohort is not None:
        metrics["cohort_sha256"] = cohort
    return {k: np.stack(v, axis=1) for k, v in data.items()}, metrics


def batch(replay, rng):
    # whole causal episodes; no cross-session recurrent state
    samples = []
    for _ in range(4):
        data = replay[int(rng.integers(len(replay)))]
        idx = rng.integers(data["a"].shape[0], size=BATCH // 4)
        samples.append({k: v[idx] for k, v in data.items()})
    return {k: np.concatenate([s[k] for s in samples], axis=0) for k in samples[0]}


def tune(model, target, b, kind, miss_diagnostic=None, step_idx=None):
    x = b["x"]
    mask_all = b["mask"]
    q, cache = model.forward(x, mask_all)
    qc = q[:, :-1]
    active = b["active"]
    norm = max(1, int(active.sum()))
    delta = np.zeros_like(q)
    bsz, steps = qc.shape[:2]
    rows = np.arange(bsz)[:, None]
    ts = np.arange(steps)[None, :]
    if kind == "supervised":
        # Mask unavailable choices and imitate the simulator's oracle.
        logits = np.where(mask_all[:, :-1], qc, -1e9)
        logits = logits - logits.max(axis=-1, keepdims=True)
        prob = np.exp(logits)
        prob /= prob.sum(axis=-1, keepdims=True)
        prob[rows, ts, b["oracle"]] -= 1.0
        delta[:, :-1] = prob * active[..., None] / norm
    else:
        # Off-policy Soft Double Retrace(lambda) over complete replayed episodes:
        # selects legal next action with online model, evaluates with Polyak target,
        # and propagates terminal credit across the horizon when on-policy.
        nxt = greedy(q[:, 1:], mask_all[:, 1:])
        qt, _ = target.forward(x, mask_all)
        qt_next = qt[:, 1:][rows, ts, nxt]
        qa_online = qc[rows, ts, b["a"]]
        qmax_online = np.where(mask_all[:, :-1], qc, -1e9).max(axis=-1)
        c_trace = RETRACE_LAMBDA * np.exp(np.clip((qa_online - qmax_online) * 2.0, -6.0, 0.0))
        qt_cur = qt[:, :-1][rows, ts, b["a"]]
        objective = np.zeros((bsz, steps), np.float32)
        objective[:, steps - 1] = b["r"][:, steps - 1]
        for t in range(steps - 2, -1, -1):
            cont = (~b["done"][:, t]).astype(np.float32)
            objective[:, t] = b["r"][:, t] + GAMMA * cont * (
                qt_next[:, t] + c_trace[:, t + 1] * (objective[:, t + 1] - qt_cur[:, t + 1])
            )
        err = qc[rows, ts, b["a"]] - objective
        # Scale-matched Huber loss derivative (linear up to +/- HUBER_DELTA).
        # Record whether the patrol cost ablation saturates the clipped gradient.
        if miss_diagnostic is not None:
            miss_cost, counts = miss_diagnostic
            missed = (
                active[:, -1]
                & b["done"][:, -1]
                & (b["a"][:, -1] == 0)
                & np.isclose(b["r"][:, -1], -miss_cost - 0.02)
            )
            error_at_six = err[missed, -1] - (miss_cost - 6)
            error_at_ten = error_at_six + 4
            counts["sampled_terminal_misses"] += int(missed.sum())
            counts["same_clipped_gradient"] += int(np.sum(
                np.clip(error_at_six, -HUBER_DELTA, HUBER_DELTA)
                == np.clip(error_at_ten, -HUBER_DELTA, HUBER_DELTA)
            ))
            counts["positive_clipped_at_six"] += int(np.sum(error_at_six >= HUBER_DELTA))
        clipped = np.clip(err, -HUBER_DELTA, HUBER_DELTA)
        rms = float(np.sqrt(np.mean(clipped[active] ** 2))) if active.any() else 1.0
        scale = max(1.0, rms)
        term = active & b["done"]
        inter = active & ~b["done"]
        n_term = int(term.sum())
        n_inter = int(inter.sum())
        if n_term > 0 and n_inter > 0 and (n_term / norm) < TERM_FLOOR:
            w = np.where(
                term,
                TERM_FLOOR / n_term,
                np.where(inter, (1.0 - TERM_FLOOR) / n_inter, 0.0),
            ).astype(np.float32)
        else:
            w = active.astype(np.float32) / norm
        delta[rows, ts, b["a"]] = (clipped / scale) * w
    model.update(x, cache, delta, step_idx=step_idx)


def make(task, seed, n, test):
    if task == "workstation":
        from workstation_env import Workstation
        return Workstation(seed, n, test=test)
    from vigil_env import Vigil
    return Vigil(seed, n, test=test)


def train(task, arm, seed, rounds):
    env = make(task, seed, BATCH, False)
    x, m = env.reset()
    model = Policy(
        x.shape[-1],
        m.shape[-1],
        arm in ("supervised", "recurrent_dqn", "hybrid"),
        seed,
        total_steps=rounds * UPDATES,
    )
    target = copy.deepcopy(model)
    rng = np.random.default_rng(10000 + seed)
    replay = []
    start = time.monotonic()
    steps = 0
    exposure = 0
    for i in range(rounds):
        if arm == "hybrid" and i == rounds // 4:
            model.reset_optimizer()
            target.p = {k: v.copy() for k, v in model.p.items()}
        env = make(task, seed * 100000 + i, BATCH, False)
        # First four rounds collect identical oracle/random behavior across arms.
        # Thereafter every policy explores its own actions at the same epsilon.
        warm = i < 4
        epsilon = 1.0 if warm else float(0.65 - (0.65 - 0.08) * (i - 4) / max(1, rounds - 5))
        episode, _ = rollout(env, model, rng, epsilon, expert_probability=0.40 if warm else 0)
        exposure += int(episode["active"].sum())
        replay.append(episode)
        if len(replay) > MAX_REPLAY:
            replay.pop(0)
        kind = "supervised" if arm.startswith("supervised") or (arm == "hybrid" and i < rounds // 4) else "q"
        for _ in range(UPDATES):
            tune(model, target, batch(replay, rng), kind, step_idx=steps)
            steps += 1
            polyak_update(target, model)
    tests = {}
    for name, ev_seed, shift in TEST_COHORTS:
        # The exact same held-out cohorts are used by every fit; no teacher calls.
        _, metrics = rollout(make(task, ev_seed, 512, shift), model, np.random.default_rng(3), labels=False)
        tests[name] = metrics
    assert all(np.isfinite(v).all() for v in model.p.values())
    return dict(
        task=task, arm=arm, seed=seed, train_episodes=rounds * BATCH, active_transitions=exposure,
        gradient_updates=steps, parameters=sum(v.size for v in model.p.values()),
        elapsed_seconds=round(time.monotonic() - start, 3), tests=tests,
        fitted_weights_sha256=fingerprint(model.p), train_seed_start=seed * 100000,
        test_cohort_seeds={name: cohort_seed for name, cohort_seed, _ in TEST_COHORTS},
        numpy_version=np.__version__, evidence_scope="synthetic_pilot",
    )

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--task",choices=["workstation","vigil"],required=True)
    parser.add_argument("--rounds",type=int,default=56)
    parser.add_argument("--seeds",type=int,default=5,choices=range(1,6))
    parser.add_argument("--arms",nargs="+",choices=ARMS,default=list(ARMS))
    parser.add_argument("--output",type=Path,required=True)
    args=parser.parse_args()
    if not 1 <= args.rounds <= 1_000:
        parser.error("--rounds must be between 1 and 1000")
    if len(set(args.arms)) != len(args.arms):
        parser.error("--arms must be unique")
    args.output.parent.mkdir(parents=True,exist_ok=True)
    # Write results incrementally so completed fits are auditable.
    rows=[]
    for seed in FIT_SEEDS[:args.seeds]:
        for arm in args.arms:
            row=train(args.task,arm,seed,args.rounds)
            rows.append(row)
            print("RESULT "+json.dumps(row,sort_keys=True,allow_nan=False),flush=True)
            args.output.write_text(json.dumps(rows,indent=2,allow_nan=False)+"\n")
    print("COMPLETE",args.task,len(rows),flush=True)

if __name__=="__main__":
    main()
