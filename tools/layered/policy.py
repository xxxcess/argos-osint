"""Shared observation-only graph policy, trained on simulated sessions."""
import numpy as np
import torch
from torch import nn
from torch.nn import functional as F


class Layered(nn.Module):
    """Nodes are Studio analytical lenses or Vigil activity channels.

    Edges are learned from the current public observations. Memory is scoped
    to one node of one session. No outcome, episode ID or oracle input.
    """
    def __init__(self, task, graph=True, width=16):
        super().__init__()
        self.vigil = task == "vigil"
        self.graph = graph
        self.count = 2 if self.vigil else 5
        self.register_buffer("identity", torch.eye(self.count))
        self.encoder = nn.Sequential(nn.Linear(9 if self.vigil else 16, width),
                                     nn.SiLU(), nn.Linear(width, width), nn.SiLU())
        self.message = nn.Linear(width, width, bias=False)
        self.memory = nn.GRU(width, width, batch_first=True)
        self.local = nn.Sequential(nn.Linear(width * 2, width), nn.SiLU(), nn.Linear(width, 2))
        self.stop = nn.Linear(width, 1)
        self.value = nn.Sequential(nn.Linear(width, width), nn.SiLU(), nn.Linear(width, 1))

    def nodes(self, x):
        b, t, _ = x.shape
        ids = self.identity.expand(b, t, -1, -1)
        if self.vigil:
            # Paired file/network volume, novelty, baselines, coverage and context.
            attrs = x[..., :12].reshape(b, t, 6, 2).transpose(-1, -2)
            time = x[..., 12:].unsqueeze(-2).expand(-1, -1, 2, -1)
            return torch.cat((attrs, time, ids), -1)
        coarse = x[..., :10].reshape(b, t, 5, 2)
        detail = x[..., 10:12].unsqueeze(-2) * x[..., 12:17].unsqueeze(-1)
        attrs = x[..., 17:37].reshape(b, t, 4, 5).transpose(-1, -2)
        budget = x[..., 37:].unsqueeze(-2).expand(-1, -1, 5, -1)
        return torch.cat((coarse, detail, attrs, budget, ids), -1)

    def forward(self, x, mask, state=None):
        z = self.encoder(self.nodes(x))
        b, t, n, d = z.shape
        if self.graph:
            # A sigmoid edge can close even when there is only one neighbour.
            weights = torch.sigmoid((z @ z.transpose(-1, -2)) / d**0.5)
            edges = weights * (1 - self.identity) / (n - 1)
            z = z + edges @ self.message(z)
        history, state = self.memory(z.transpose(1, 2).reshape(b*n, t, d), state)
        history = history.reshape(b, n, t, d).transpose(1, 2)
        pooled = history.mean(2)
        scores = self.local(torch.cat((z, history), -1))
        stop = self.stop(pooled)
        if self.vigil:
            # A low initial hazard preserves long histories for exploration.
            logits = torch.cat((stop + 4., scores.flatten(2)), -1)
        else:
            logits = torch.cat((scores.transpose(2, 3).flatten(2), stop), -1)
        return logits.masked_fill(~mask, -1e9), self.value(pooled).squeeze(-1), state

    @torch.inference_mode()
    def predict(self, x, mask, state):
        logits, _, state = self(torch.from_numpy(x)[:, None], torch.from_numpy(mask)[:, None], state)
        return logits[:, 0].numpy(), state


@torch.no_grad()
def collect(env, model, warm):
    if env.test:
        raise ValueError("training requires a training environment")
    x, m = env.reset()
    state, steps = None, []
    for _ in range(env.horizon):
        obs, mask = torch.from_numpy(x), torch.from_numpy(m)
        logits, _, state = model(obs[:, None], mask[:, None], state)
        logp = logits[:, 0].log_softmax(-1)
        actions = torch.multinomial(logp.exp(), 1).squeeze(1)
        teacher = torch.from_numpy(env.oracle_action())
        active = torch.from_numpy(~env.done)
        if warm:
            # Vigil teacher emits a terminal action. Collect extra windows
            # during supervised warm-up so type examples aren't truncated.
            actions = torch.zeros_like(teacher) if model.vigil else teacher
        x, m, r, done, _ = env.step(actions.numpy())
        steps.append((obs, mask, teacher, actions, logp.gather(1, actions[:, None])[:, 0],
                      torch.from_numpy(r), active, torch.from_numpy(done.copy())))
    return [torch.stack(field, dim=1) for field in zip(*steps)]


def update(model, optimizer, data, use_rl):
    x, mask, teacher, actions, old, reward, active, done = data
    returns = torch.zeros_like(reward)
    future = 0.
    for t in reversed(range(reward.shape[1])):
        future = reward[:, t] + .99 * future * (~done[:, t])
        returns[:, t] = future
    for _ in range(4):
        scores, values, _ = model(x, mask)
        loss = F.cross_entropy(scores[active], teacher[active])
        if use_rl:
            # Four clipped on-policy epochs with a persistent imitation anchor.
            # Return includes inspection and delay costs and missed outcomes.
            current = scores.log_softmax(-1).gather(-1, actions[..., None]).squeeze(-1)
            ratio = (current[active] - old[active]).exp()
            advantage = (returns - values.detach())[active]
            advantage = (advantage - advantage.mean()) / (advantage.std() + 1e-6)
            clipped = torch.minimum(ratio * advantage, ratio.clamp(.8, 1.2) * advantage)
            loss = loss - .5 * clipped.mean() + .05 * F.smooth_l1_loss(values[active], returns[active])
        optimizer.zero_grad(set_to_none=True)
        loss.backward()
        nn.utils.clip_grad_norm_(model.parameters(), 1., error_if_nonfinite=True)
        optimizer.step()


def train(core, task, arm, seed):
    torch.set_num_threads(1)
    torch.manual_seed(seed)
    model = Layered(task, graph=arm != "no_graph")
    optimizer = torch.optim.AdamW(model.parameters(), lr=.008)
    schedule = torch.optim.lr_scheduler.CosineAnnealingLR(optimizer, 80, eta_min=.001)
    exposure = 0
    for i in range(80):
        env = core.make(task, seed * 100000 + i, 64, False)
        data = collect(env, model, i < 20)
        exposure += int(data[6].sum())
        update(model, optimizer, data, i >= 20 and arm != "imitation")
        schedule.step()
    model.eval()
    return model.predict, {k: v.detach().numpy() for k, v in model.named_parameters()}, exposure
