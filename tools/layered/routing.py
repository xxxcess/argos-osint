"""Train one causal model and compare its early, full and routed exits."""
import numpy as np
import torch
from torch import nn
from torch.nn import functional as F

from compact import sigmoid, silu
from compare import CALIBRATION
from policy import Layered, collect


class DualExit(Layered):
    """The full policy refines the current decision, never the GRU state."""
    def __init__(self, task):
        super().__init__(task)
        self.early = nn.Linear(16, 2)
        self.early_stop = nn.Linear(16, 1)

    def order(self, local, stop):
        if self.vigil:
            return torch.cat((stop, local.flatten(2)), -1)
        return torch.cat((local.transpose(2, 3).flatten(2), stop), -1)

    def both(self, x, mask, state=None):
        z = self.encoder(self.nodes(x))
        b, t, n, d = z.shape
        h, state = self.memory(z.transpose(1, 2).reshape(b*n, t, d), state)
        h = h.reshape(b, n, t, d).transpose(1, 2)
        pool = h.mean(2)
        direct = self.order(self.early(h), self.early_stop(pool) + (4. if self.vigil else 0.))
        affinity = torch.sigmoid((h @ h.transpose(-1, -2)) / d**.5)
        edge = affinity * (1 - self.identity) / (n - 1)
        context = z + edge @ self.message(h)
        residual = self.local(torch.cat((context, h), -1))
        refined = direct + self.order(residual, self.stop(context.mean(2)))
        return (direct.masked_fill(~mask, -1e9), refined.masked_fill(~mask, -1e9),
                self.value(pool).squeeze(-1), state, pool)

    def forward(self, x, mask, state=None):
        _, scores, critic, state, _ = self.both(x, mask, state)
        return scores, critic, state


def update(model, optimizer, data, rl):
    x, mask, teacher, act, old, reward, active, done = data
    returns = torch.zeros_like(reward)
    future = 0.
    for t in reversed(range(reward.size(1))):
        future = reward[:, t] + .99 * future * ~done[:, t]
        returns[:, t] = future
    for _ in range(4):
        early, full, value, _, _ = model.both(x, mask)
        loss = (F.cross_entropy(full[active], teacher[active]) +
                .75 * F.cross_entropy(early[active], teacher[active]))
        if rl:
            logp = full.log_softmax(-1).gather(2, act[..., None]).squeeze(-1)
            ratio = (logp[active] - old[active]).exp()
            advantage = (returns - value.detach())[active]
            advantage = (advantage - advantage.mean()) / (advantage.std() + 1e-6)
            objective = torch.minimum(ratio * advantage, ratio.clamp(.8, 1.2) * advantage)
            loss = loss - .5 * objective.mean() + .05 * F.smooth_l1_loss(value[active], returns[active])
        optimizer.zero_grad(set_to_none=True)
        loss.backward()
        nn.utils.clip_grad_norm_(model.parameters(), 1., error_if_nonfinite=True)
        optimizer.step()


def features(early, mask, pool):
    # A single legal action identifies an absorbed row in both pilot environments.
    best = np.partition(early, -2, axis=1)[:, -2:]
    gap = np.minimum(best[:, 1] - best[:, 0], 8.) / 8.
    return np.column_stack((pool, gap, gap*gap, mask.mean(1), np.ones(len(gap))))


@torch.no_grad()
def fit_gate(model, batches):
    # Training rollouts only. No evaluation outcome or calibration seed here.
    inputs, targets = [], []
    for x, mask, teacher, _, _, _, active, _ in batches:
        early, full, _, _, pool = model.both(x, mask)
        use = active & (mask.sum(-1) > 1)
        inputs.append(features(early[use].numpy(), mask[use].numpy(), pool[use].numpy()))
        gain = (F.cross_entropy(early[use], teacher[use], reduction="none") -
                F.cross_entropy(full[use], teacher[use], reduction="none"))
        targets.append(gain.numpy())
    if not targets or not any(map(len, targets)):
        raise ValueError("no active training decisions")
    design, gain = np.concatenate(inputs), np.concatenate(targets)
    coef = np.linalg.solve(design.T @ design + np.eye(design.shape[1]), design.T @ gain)
    estimate = design @ coef
    # A training budget, not a test-batch quota. Each test decision stands alone.
    cutoff = max(0., float(np.quantile(estimate, .75, method="higher")))
    return {"gate": coef, "cut": np.array([cutoff])}, {
        "training_rows": len(gain), "training_rate": float((estimate > cutoff).mean()),
        "mean_training_log_loss_gain": float(gain.mean()), "threshold": cutoff}


def studio_margins(early, full, active):
    """Guard near ties by early-winner family and always refine proposed STOP."""
    early, full = early[active], full[active]
    winner = early.argmax(1)
    disagree = winner != full.argmax(1)
    top = np.partition(early, -2, axis=1)[:, -2:]
    gap = top[:, 1] - top[:, 0]
    thresholds, counts = [], []
    for family in range(3):
        rows = winner // 5 == family  # inspect 0–4, verify 5–9, stop 10
        changed = rows & disagree
        # Never terminate on the early exit. Unsupported families also fail closed.
        limit = np.inf
        if family != 2 and rows.any():
            limit = float(gap[changed].max(initial=0.)) + 1.
        thresholds.append(limit)
        counts.append(dict(active=int(rows.sum()), disagreements=int(changed.sum())))
    return np.array(thresholds), counts


def calibrate_studio(core, weights):
    """Use only actor outputs on full-head paths. No labels or test sessions."""
    early = Routed("workstation", weights, "light")
    full = Routed("workstation", weights, "always")
    env = core.make("workstation", CALIBRATION, 4096, True)
    x, mask = env.reset()
    state, rows = None, []
    for _ in range(env.horizon):
        direct, _ = early(x, mask, state)
        refined, state = full(x, mask, state)
        rows.append((direct, refined, mask.sum(1) > 1))
        x, mask, *_ = env.step(refined.argmax(1))
    return studio_margins(*(np.concatenate(group) for group in zip(*rows)))


def fit(core, task, seed):
    torch.set_num_threads(1)
    torch.manual_seed(seed)
    model = DualExit(task)
    opt = torch.optim.AdamW(model.parameters(), lr=.008)
    schedule = torch.optim.lr_scheduler.CosineAnnealingLR(opt, 80, eta_min=.001)
    batches, steps = [], 0
    for i in range(80):
        data = collect(core.make(task, seed * 100000 + i, 64, False), model, i < 20)
        steps += int(data[6].sum())
        update(model, opt, data, i >= 20)
        schedule.step()
        if i >= 60:
            batches.append(data)
    model.eval()
    gate, info = fit_gate(model, batches)
    weights = {k: v.detach().numpy() for k, v in model.named_parameters()}
    if task == "workstation":
        limits, counts = calibrate_studio(core, weights)
        gate["studio_margins"] = limits
        info.update(calibration_seed=CALIBRATION, family_counts=counts,
                    family_limits=[float(v) if np.isfinite(v) else None for v in limits])
    return {**weights, **gate}, dict(info, active_train_steps=steps, optimizer_steps=320)


class Routed:
    """One-step NumPy actor. Only the selected subbatch reaches the graph."""
    def __init__(self, task, weights, mode):
        valid_gain = task == "workstation" and mode == "gain"
        if task not in ("vigil", "workstation") or (
                mode not in ("always", "light", "selective") and not valid_gain):
            raise ValueError("invalid routed policy")
        self.vigil = task == "vigil"
        self.n = 2 if self.vigil else 5
        self.identity = np.eye(self.n, dtype=np.float32)
        self.edges = (1 - self.identity) / (self.n - 1)
        self.p, self.mode = weights, mode
        self.guarded = mode == "selective" and not self.vigil
        if self.guarded:
            self.limits = weights["studio_margins"]
        elif mode in ("gain", "selective"):
            self.gap, self.square, self.legal, self.offset = weights["gate"][-4:].tolist()
            self.threshold = float(weights["cut"][0])
        self.reset_counts()

    def reset_counts(self):
        self.active = self.selected = 0

    def counts(self):
        return dict(active_steps=self.active, graph_steps=self.selected,
                    activation_rate=self.selected / max(1, self.active))

    def linear(self, x, name):
        return x @ self.p[name + ".weight"].T + self.p[name + ".bias"]

    def encode(self, x):
        b = len(x)
        ids = np.broadcast_to(self.identity, (b, self.n, self.n))
        if self.vigil:
            time = np.broadcast_to(x[:, None, 12:], (b, 2, 1))
            fields = (x[:, :12].reshape(b, 6, 2).transpose(0, 2, 1), time, ids)
        else:
            budget = np.broadcast_to(x[:, None, 37:], (b, 5, 3))
            detail = x[:, None, 10:12] * x[:, 12:17, None]
            attrs = x[:, 17:37].reshape(b, 4, 5).transpose(0, 2, 1)
            fields = (x[:, :10].reshape(b, 5, 2), detail, attrs, budget, ids)
        first = silu(self.linear(np.concatenate(fields, -1), "encoder.0"))
        return silu(self.linear(first, "encoder.2"))

    def memory(self, z, state):
        if state is None:
            state = np.zeros_like(z)
        p = self.p
        a = z @ p["memory.weight_ih_l0"].T + p["memory.bias_ih_l0"]
        b = state @ p["memory.weight_hh_l0"].T + p["memory.bias_hh_l0"]
        width = z.shape[-1]
        gates = sigmoid(a[..., :2*width] + b[..., :2*width])
        candidate = np.tanh(a[..., 2*width:] + gates[..., :width] * b[..., 2*width:])
        return candidate + gates[..., width:] * (state - candidate)

    def order(self, local, stop):
        if self.vigil:
            return np.concatenate((stop, local.reshape(len(local), -1)), -1)
        return np.concatenate((local.transpose(0, 2, 1).reshape(len(local), -1), stop), -1)

    def refine(self, z, h):
        affinity = sigmoid(h @ h.transpose(0, 2, 1) / h.shape[-1]**.5)
        context = z + (affinity * self.edges) @ (h @ self.p["message.weight"].T)
        hidden = silu(self.linear(np.concatenate((context, h), -1), "local.0"))
        return self.order(self.linear(hidden, "local.2"), self.linear(context.mean(1), "stop"))

    def __call__(self, x, mask, state):
        z = self.encode(x)
        h = self.memory(z, state)
        pool = h.mean(1)
        direct = self.order(self.linear(h, "early"),
                            self.linear(pool, "early_stop") + (4. if self.vigil else 0.))
        direct[~mask] = -1e9
        if len(x) == 1:
            # Avoid allocating a feature matrix for individual UI decisions.
            count = int(mask.sum())
            if count <= 1:
                return direct, h
            self.active += 1
            use = self.mode == "always"
            if self.guarded:
                second, top = sorted(direct[0].tolist())[-2:]
                use = np.float32(top - second) <= self.limits[direct[0].argmax() // 5]
            elif self.mode in ("gain", "selective"):
                second, top = sorted(direct[0].tolist())[-2:]
                gap = min(1., float(np.float32((top - second) / 8.)))
                estimate = (float(pool[0] @ self.p["gate"][:-4]) + gap * self.gap +
                            float(np.float32(gap * gap)) * self.square +
                            (count / mask.shape[1]) * self.legal + self.offset)
                use = estimate > self.threshold
            if use:
                self.selected += 1
                direct += self.refine(z, h)
                direct[~mask] = -1e9
            return direct, h
        active = mask.sum(1) > 1
        self.active += int(active.sum())
        if self.mode == "light":
            return direct, h
        selected = active
        if self.guarded:
            top = np.partition(direct, -2, axis=1)[:, -2:]
            selected = active & ((top[:, 1] - top[:, 0]) <= self.limits[direct.argmax(1) // 5])
        elif self.mode in ("gain", "selective"):
            selected = active & ((features(direct, mask, pool) @ self.p["gate"]) > self.p["cut"])
        if selected.any():
            self.selected += int(selected.sum())
            if selected.all():
                direct += self.refine(z, h)
            else:
                direct[selected] += self.refine(z[selected], h[selected])
            direct[~mask] = -1e9
        return direct, h
