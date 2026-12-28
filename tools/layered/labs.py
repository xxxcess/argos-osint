"""Offline Kingdoms and Infil policy comparison on paired synthetic episodes."""

import argparse
import hashlib
import json
from pathlib import Path
import random
import sys
import time

import numpy as np
import torch
from torch import nn
from torch.nn import functional as F

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bbk-trainer" / "neural"))
from controlled_rank_protocol import UTILITY_WEIGHTS, assert_disjoint, cases, utility
from labs_scenarios import DOMAINS, FEATURE_DIM, STOP, WAIT
from lab_decisions import argmax, cue, null_aware_gate
from lab_calibration import fit_auxiliary


ARMS = ("domain_cues", "adaptive", "plain_null_aware", "graph_gru", "layered", "utility_gate", "selective")
# Utility points per continuation call, fixed before evaluation.
PLANNER_PRICE = .01
# Training-calibration choice for rechecking a proposed STOP in the stream.
INFIL_PROBE_FLOOR = .06
SEEDS = (80121, 80122, 80123)
# Index the STOP action last. The first ten positions are legal only when visible.
WIDTH, ACTIONS, HORIZON = 16, WAIT + 2, 6


def frame(candidates, previous):
    """Use public information only. Adjacent probes must share an observed key."""
    x = np.zeros((ACTIONS, FEATURE_DIM), dtype=np.float32)
    legal = np.zeros(ACTIONS, dtype=bool)
    groups = np.full(ACTIONS, -1)
    for c in candidates:
        x[c.action_id] = c.features
        legal[c.action_id] = True
        groups[c.action_id] = c.group
    adjacency = (groups[:, None] == groups[None, :]) & (groups[:, None] >= 0)
    np.fill_diagonal(adjacency, False)
    return x, legal, adjacency, previous


def receipt(candidates, outcome):
    c = next(c for c in candidates if c.action_id == outcome.action_id)
    return np.array((*c.features, outcome.hit, outcome.work), dtype=np.float32)


def collect(scenarios, seed):
    """Explore non-terminal actions with random and cue-led trajectories."""
    rng = random.Random(seed)
    frames = []
    for s in scenarios:
        if s.split != "train":
            raise ValueError("training scenarios only")
        episode = s.new_episode()
        previous = np.zeros(FEATURE_DIM + 2, dtype=np.float32)
        observations = []
        while not episode.done:
            cs = episode.observe()
            # Private labels are training targets only. Future content is excluded.
            labels = np.zeros(ACTIONS, dtype=np.float32)
            for c in cs:
                if c.action_id not in (STOP, WAIT):
                    labels[c.action_id] = s._items[c.action_id].target
            labels[STOP] = not any(i.target for i in s._items)
            probes = [c for c in cs if c.action_id not in (STOP, WAIT)]
            if any(c.action_id == WAIT for c in cs) and (not probes or rng.random() < .25):
                action = WAIT
            elif probes:
                selected = (rng.choice(probes) if rng.random() < .45 else
                            max(probes, key=lambda c: cue(s.domain, c, adaptive=True)))
                action = selected.action_id
            else:
                action = STOP
            result = episode.step(action)
            observations.append((*frame(cs, previous), labels, action % ACTIONS, episode.done))
            previous = receipt(cs, result)
        while len(observations) < HORIZON:
            observations.append(tuple(np.zeros_like(v) for v in observations[0]))
        frames.append(observations)
    return tuple(torch.from_numpy(np.stack([np.stack([step[i] for step in episode])
                                           for episode in frames])) for i in range(7))


class Investigator(nn.Module):
    def __init__(self):
        super().__init__()
        self.encode = nn.Sequential(nn.Linear(FEATURE_DIM, WIDTH), nn.SiLU())
        self.memory = nn.GRU(FEATURE_DIM + 2, WIDTH, batch_first=True)
        self.graph = nn.Sequential(nn.Linear(WIDTH * 4, WIDTH), nn.SiLU())
        self.predict = nn.Linear(WIDTH, 1)
        self.future = nn.Sequential(nn.Linear(WIDTH + 6, WIDTH), nn.SiLU(), nn.Linear(WIDTH, 1))

    def perceive(self, x, legal, adjacency, previous, state=None):
        history, state = self.memory(previous, state)
        h = self.encode((x - .5) * 4.)
        neighbors = adjacency.float()
        messages = (neighbors @ h) / neighbors.sum(-1, keepdim=True).clamp(min=1.)
        valid = legal.unsqueeze(-1)
        context = (h * valid).sum(-2, keepdim=True) / valid.sum(-2, keepdim=True).clamp(min=1)
        evidence = self.graph(torch.cat((h, messages, context.expand_as(h),
                                         history.unsqueeze(-2).expand_as(h)), -1))
        return evidence, self.predict(evidence).squeeze(-1), state

    def plan(self, x, legal, evidence, logits, layered):
        p = logits.sigmoid()
        # Expected immediate utility, including the repository's no-probe bonus.
        w = UTILITY_WEIGHTS
        score = w["false_probe"] + (w["hit"] - w["false_probe"]) * p
        score[..., WAIT] = w["wait"]
        score[..., STOP] = p[..., STOP] * w["null_no_probe"] * (x[..., STOP, 9:11].sum(-1) == 0)
        if layered:
            available = p.masked_fill(~legal, 0.).clone()
            available[..., WAIT:] = 0.
            top = available.topk(2).values
            other = torch.where(available == top[..., :1], top[..., 1:], top[..., :1])
            features = torch.cat((evidence, x[..., 11:14], p.unsqueeze(-1), other.unsqueeze(-1),
                                  (available.sum(-1, keepdim=True) - available).unsqueeze(-1)), -1)
            value = F.softplus(self.future(features).squeeze(-1))
            # STOP is terminal. One remaining action means no continuation.
            score = score + value * (x[..., 11] > .251) * (x[..., 15] == 0)
        return score.masked_fill(~legal, -torch.inf)


def fit(scenarios, seed):
    torch.manual_seed(seed)
    model = Investigator()
    x, legal, adj, previous, y, action, done = collect(scenarios, seed)
    opt = torch.optim.AdamW(model.parameters(), lr=.008)
    for _ in range(28):
        for i in torch.randperm(len(x)).split(64):
            _, z, _ = model.perceive(x[i], legal[i], adj[i], previous[i])
            mask = legal[i].clone()
            mask[..., WAIT] = False
            loss = F.binary_cross_entropy_with_logits(z[mask], y[i][mask])
            opt.zero_grad()
            loss.backward()
            opt.step()
    # Fitted Q iteration. Freeze supervision, fit expected future utility on
    # logged legal actions with targets fixed for each Bellman iteration.
    with torch.no_grad():
        h, z, _ = model.perceive(x, legal, adj, previous)
    opt = torch.optim.AdamW(model.future.parameters(), lr=.01)
    mask = legal[..., STOP] & ~done
    for iteration in range(HORIZON - 1):
        with torch.no_grad():
            q = model.plan(x, legal, h, z, iteration > 0)
            target = torch.zeros_like(done, dtype=x.dtype)
            target[:, :-1] = q[:, 1:].amax(-1)
            target[~mask] = 0.
        for _ in range(5):
            for i in torch.randperm(len(x)).split(64):
                q = model.plan(x[i], legal[i], h[i], z[i], True)
                base = model.plan(x[i], legal[i], h[i], z[i], False)
                a = action[i].unsqueeze(-1)
                selected = q.gather(-1, a).squeeze(-1)[mask[i]]
                immediate = base.gather(-1, a).squeeze(-1)[mask[i]]
                loss = F.mse_loss(selected - immediate, target[i][mask[i]])
                opt.zero_grad()
                loss.backward()
                opt.step()
    return model.eval()


def routing_features(cs, logits):
    """Cheap ordered features from visible cues and the shared supervised head."""
    p = logits.sigmoid().flatten().tolist()
    stop = next(c for c in cs if c.action_id == STOP)
    hits, misses, budget, _, pending = stop.features[9:14]
    visible = sorted((p[c.action_id] for c in cs if c.action_id not in (STOP, WAIT)),
                     reverse=True)
    first, second = (visible + [0., 0.])[:2]
    return (1., budget, pending, hits, misses, p[STOP], first, first - second,
            sum(visible)/10, pending*(1-first), float(first < .15), float(pending > 0))


def fit_router(model, calibration):
    """Estimate marginal value of a planner call with paired train-only rollouts."""
    samples, gains = [], []
    for s in calibration:
        if s.split != "train":
            raise ValueError("router calibration requires training scenarios")
        logged = []
        full = run(s, "layered", model, None, log=logged)
        for step, (features, changes_action) in enumerate(logged):
            if features[1] <= .251:  # no continuation is possible on the final turn
                continue
            delta = 0.
            if changes_action:
                skipped = run(s, "layered", model, None, skip=step)
                delta = full["utility"] - skipped["utility"]
            samples.append(features)
            gains.append(delta)
    if not samples:
        raise ValueError("missing router samples")
    x = np.asarray(samples)
    # Ridge shrinkage reduces the influence of isolated counterfactual wins.
    penalty = np.eye(x.shape[1]) * 2.
    penalty[0, 0] = 0.
    return np.linalg.solve(x.T @ x + penalty, x.T @ gains)


def guard_infil_stop(action, features, logits, legal):
    """Avoid losing buffered evidence or a plausible last probe to early STOP."""
    if action != STOP:
        return action
    # In this simulator 4–6 turns are available. A wait on the last turn
    # consumes the budget before the next observation, so never add it there.
    if features[1] > .251 and features[2] > 0:
        return WAIT
    if features[6] >= INFIL_PROBE_FLOOR:
        scores = logits[..., :WAIT].masked_fill(~legal[..., :WAIT], -torch.inf)
        return scores.argmax().item()
    return STOP


@torch.no_grad()
def run(s, arm, model, aux, router=None, *, log=None, skip=None):
    if arm not in ARMS or (arm in ("utility_gate", "selective") and router is None):
        raise ValueError("unknown policy or missing trained router")
    if s.split != "train" and (log is not None or skip is not None):
        raise ValueError("counterfactual traces require training scenarios")
    activation = []
    ep = s.new_episode()
    history, latency, receipts = [], [], []
    state = None
    previous = np.zeros(FEATURE_DIM + 2, dtype=np.float32)
    while not ep.done:
        start = time.process_time_ns()
        use_planner = False
        if arm in ("adaptive", "domain_cues"):
            action = ep.control_action(arm)
        else:
            cs = ep.observe()
            if arm == "plain_null_aware":
                pred = aux.predict(s.domain, cs, history)
                action = null_aware_gate(s.domain, cs, history, pred=pred)
                if action is None:
                    action = argmax(pred["plain_calibrated"])
            else:
                x, legal, adj, prev = (torch.from_numpy(v)[None, None] for v in frame(cs, previous))
                h, z, state = model.perceive(x, legal, adj, prev, state)
                use_planner = arm == "layered" and len(history) != skip
                if arm in ("utility_gate", "selective"):
                    features = routing_features(cs, z)
                    use_planner = features[1] > .251 and float(router @ features) > PLANNER_PRICE
                q = model.plan(x, legal, h, z, use_planner)
                if log is not None:
                    direct = model.plan(x, legal, h, z, False)
                    log.append((routing_features(cs, z), direct.argmax().item() != q.argmax().item()))
                if not q[legal].isfinite().all():
                    raise ValueError("invalid policy output")
                index = q.argmax().item()
                action = STOP if index == ACTIONS - 1 else index
                if arm == "selective" and s.domain == "infil":
                    action = guard_infil_stop(action, features, z, legal)
        latency.append((time.process_time_ns() - start) / 1e6)
        activation.append(use_planner)
        result = ep.step(action)  # simulator rejects illegal, repeated and unreleased probes
        if arm in ("graph_gru", "layered", "utility_gate", "selective"):
            previous = receipt(cs, result)
        history.append((action, result.hit))
        receipts.append({"action": action, "hit": result.hit, "work": result.work})
    metrics = ep.metrics()
    exact = metrics["hits"] == metrics["target_total"] and metrics["false_probes"] == 0
    return dict(metrics, utility=utility(metrics), exact_session=exact, latency=latency,
                receipts=receipts, activation=activation)


def summarize(rows):
    n = len(rows)
    hits, probes, targets = (sum(r[k] for r in rows) for k in ("hits", "probes", "target_total"))
    latency = [ms for r in rows for ms in r["latency"]]
    calls = sum(sum(r["activation"]) for r in rows)
    return {
        "planner_calls": calls, "activation": calls / len(latency),
        "episodes_with_planner": sum(any(r["activation"]) for r in rows),
        "episodes": n, "decisions": len(latency), "hits": hits, "probes": probes,
        "targets": targets, "precision": hits/max(1, probes), "recall": hits/max(1, targets),
        "f1": 2*hits/max(1, probes + targets),
        "p95_decision_cpu_ms": float(np.percentile(latency, 95)),
        "mean_episode_cpu_ms": sum(latency)/n,
        **{k: sum(r[k] for r in rows)/n for k in ("utility", "work", "false_probes", "false_stop", "waits", "exact_session")},
        "receipts_sha256": hashlib.sha256(json.dumps([r["receipts"] for r in rows]).encode()).hexdigest(),
    }


def compare(arms, candidate="layered"):
    """Descriptive paired changes, preserving the training seed as a block."""
    result = {}
    for name, baseline in arms.items():
        if name == candidate:
            continue
        changes = {}
        for metric in ("utility", "exact_session", "work"):
            delta = np.array([float(a[metric]) - float(b[metric])
                              for a, b in zip(arms[candidate], baseline, strict=True)])
            changes[metric] = {"mean_delta": float(delta.mean()),
                               "seed_deltas": delta.reshape(len(SEEDS), -1).mean(1).tolist(),
                               "increased": int((delta > 1e-9).sum()),
                               "decreased": int((delta < -1e-9).sum())}
        result[name] = changes
    return result


def experiment():
    torch.set_num_threads(1)
    report = {"torch": str(torch.__version__), "numpy": np.__version__, "fits": [], "panels": {}, "paired": {},
              "paired_selective": {}, "planner_price": PLANNER_PRICE,
              "infil_probe_floor": INFIL_PROBE_FLOOR}
    all_rows = {}
    blocks = [[cases("train", seed, 64), cases("train", seed+100, 16),
               cases("heldout", seed+200, 48), cases("heldout", seed+300, 48, shifted=True),
               cases("heldout", seed+400, 48), cases("heldout", seed+500, 48),
               cases("heldout", seed+600, 48, shifted=True)]
              for seed in SEEDS]
    checks = assert_disjoint(*(panel for block in blocks for panel in block))
    for index, (seed, populations) in enumerate(zip(SEEDS, blocks, strict=True)):
        size = len(populations)
        audit = checks[size*index:size*(index+1)]
        train, cal, fresh, shift, independent, unseen, unseen_shift = populations
        started = time.process_time()
        aux, _ = fit_auxiliary(train, cal)
        aux_time = time.process_time() - started
        fit_report = {"seed": seed, "populations": [p["content_sha256"] for p in audit],
                      "aux_cpu_s": aux_time, "panels": {}}
        for domain in DOMAINS:
            started = time.process_time()
            model = fit([s for s in train if s.domain == domain], seed)
            fit_report[domain] = {
                "train_cpu_s": time.process_time() - started,
                "parameters": sum(w.numel() for w in model.parameters()),
                "sha256": hashlib.sha256(b"".join(w.detach().numpy().tobytes()
                                                  for w in model.parameters())).hexdigest(),
            }
            started = time.process_time()
            router = fit_router(model, [s for s in cal if s.domain == domain])
            fit_report[domain]["router"] = router.tolist()
            fit_report[domain]["router_cpu_s"] = time.process_time() - started
            for panel, scenarios in (("fresh", fresh), ("shift", shift), ("independent", independent),
                                     ("unseen", unseen), ("unseen_shift", unseen_shift)):
                key = f"{domain}_{panel}"
                test = [s for s in scenarios if s.domain == domain]
                rows = {a: [run(s, a, model, aux, router) for s in test] for a in ARMS}
                fit_report["panels"][key] = {a: summarize(v) for a, v in rows.items()}
                fit_report["panels"][key]["trace"] = {
                    "scenario": test[0].scenario_id, "receipts": rows["layered"][0]["receipts"],
                    "selective_receipts": rows["selective"][0]["receipts"],
                    "activation": rows["selective"][0]["activation"]}
                for arm, values in rows.items():
                    all_rows.setdefault(key, {}).setdefault(arm, []).extend(values)
            print("completed", seed, domain, flush=True)
        report["fits"].append(fit_report)
    for key, arms in all_rows.items():
        report["panels"][key] = {a: summarize(v) for a, v in arms.items()}
        report["paired"][key] = compare(arms)
        report["paired_selective"][key] = compare(arms, "selective")
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    path = parser.parse_args().output
    path.parent.mkdir(exist_ok=True, parents=True)
    path.write_text(json.dumps(experiment(), indent=2, allow_nan=False) + "\n")
