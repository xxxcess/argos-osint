"""Compact, causal planner routing on offline Kingdoms and Infil episodes."""
import argparse
import gzip
import json
from pathlib import Path
from time import process_time_ns

import numpy as np
import torch

import labs
from parallel_labs import fingerprint
from topology_labs import summary
from topology_labs_transfer import restore

CUES = ("best", "ambiguity", "budget", "pending", "change", "surprise")
WIDTH = {"snapshot": 4, "change": 5, "observer": 6, "transfer": 6}
ARMS = ("selective", "direct", "always", "refit", *WIDTH)
PANELS = ((3100, "fresh"), (3200, "degraded"))


def observe(features, last_best, error):
    best = features[6]
    change = 0. if last_best is None else abs(best-last_best)
    return (1., best, 1.-features[7], features[1], features[2], change, error)


def prediction_error(probability, hit):
    return 0. if probability is None else abs(probability-float(hit))


def descriptor(arm, full, compact):
    return compact[:WIDTH[arm]+1] if arm in WIDTH else full


@torch.no_grad()
def run(s, model, arm, weights=None, *, record=False, flip=None):
    """Flip one planner decision only on a training replay."""
    if arm not in ARMS:
        raise ValueError("unknown arm")
    if flip is not None and (s.split != "train" or arm != "selective"):
        raise ValueError("interventions require training incumbent trajectories")
    started = process_time_ns()
    ep = s.new_episode()
    latency, activation, receipts, steps = [], [], [], []
    state = last_best = None
    error = 0.
    previous = np.zeros(labs.FEATURE_DIM+2, dtype=np.float32)
    monitor = arm in WIDTH or record
    forecast = arm in ('observer', 'transfer') or record
    while not ep.done:
        start = process_time_ns()
        cs = ep.observe()
        x, legal, adj, prev = (torch.from_numpy(v)[None, None] for v in labs.frame(cs, previous))
        h, logits, state = model.perceive(x, legal, adj, prev, state)
        full = labs.routing_features(cs, logits)
        eligible = full[1] > .251
        compact = observe(full, last_best, error) if monitor else None
        gain = None
        if not eligible or arm == "direct":
            plan = False
        elif arm == "always":
            plan = True
        else:
            gain = float(weights @ descriptor(arm, full, compact))
            plan = gain > labs.PLANNER_PRICE
        if flip == len(receipts):
            if not eligible:
                raise ValueError("cannot intervene on final turn")
            plan = not plan
        q = model.plan(x, legal, h, logits, plan)
        if not q[legal].isfinite().all():
            raise ValueError("invalid score")
        index = q.argmax().item()
        action = labs.STOP if index == labs.ACTIONS-1 else index
        if s.domain == "infil":
            action = labs.guard_infil_stop(action, full, logits, legal)
        prediction = None
        if monitor:
            last_best = full[6]
        if forecast and 0 <= action < labs.WAIT:
            prediction = logits[0, 0, action].sigmoid().item()
        decision = process_time_ns() - start
        result = ep.step(action)
        previous = labs.receipt(cs, result)
        if forecast:
            begin = process_time_ns()
            error = prediction_error(prediction, result.hit)
            decision += process_time_ns()-begin
        latency.append(decision/1e6)
        activation.append(plan)
        receipts.append(dict(action=action, hit=result.hit, work=result.work))
        if record:
            steps.append(dict(step=len(receipts), full=full, cues=dict(zip(CUES, compact[1:])),
                              eligible=eligible, gain=gain, plan=plan, prediction=prediction,
                              **receipts[-1]))
    if flip is not None and not 0 <= flip < len(receipts):
        raise ValueError("unreachable intervention")
    m = ep.metrics()
    row = dict(m, utility=labs.utility(m),
               exact_session=m["hits"] == m["target_total"] and m["false_probes"] == 0,
               receipts=receipts, activation=activation, latency=latency)
    row["episode_cpu_ms"] = (process_time_ns()-started)/1e6
    if record:
        row["steps"] = steps
    return row


def interventions(s, model, router):
    """An actual alternative rollout for every eligible incumbent state."""
    if s.split != "train":
        raise ValueError("training scenarios only")
    base = run(s, model, "selective", router, record=True)
    for i, step in enumerate(base["steps"]):
        if not step["eligible"]:
            continue
        other = run(s, model, "selective", router, record=True, flip=i)
        alt = other["steps"][i]
        if (base["steps"][:i] != other["steps"][:i] or step["full"] != alt["full"]
                or step["cues"] != alt["cues"] or step["plan"] == alt["plan"]):
            raise ValueError("counterfactual state mismatch")
        plan, direct = (base, other) if step["plan"] else (other, base)
        delta = plan["utility"]-direct["utility"]
        if step["action"] == alt["action"] and plan["receipts"] != direct["receipts"]:
            raise ValueError("identical actions must have identical continuations")
        yield dict(scenario=s.scenario_id, step=i+1, full=step["full"],
                   compact=(1., *step["cues"].values()), gain=delta,
                   plan_utility=plan["utility"], direct_utility=direct["utility"],
                   plan=plan["receipts"], direct=direct["receipts"])


def fit_gates(rows):
    y = np.array([r["gain"] for r in rows])
    models = {}
    for arm in ("refit", "snapshot", "change", "observer"):
        x = np.asarray([descriptor(arm, r["full"], r["compact"]) for r in rows])
        penalty = 2.*np.eye(x.shape[1])
        penalty[0, 0] = 0.
        models[arm] = np.linalg.solve(x.T @ x + penalty, x.T @ y).tolist()
    return dict(weights=models, pairs=len(rows), wins=int((y > 1e-9).sum()),
                losses=int((y < -1e-9).sum()), mean_gain=float(y.mean()))


def population(seed, domain, offset, size):
    return [s for s in labs.cases("train", seed+offset, size) if s.domain == domain]


def train(output, cache):
    torch.set_num_threads(1)
    output.mkdir(exist_ok=True, parents=True)
    fits = []
    with gzip.open(output/"interventions.jsonl.gz", "wt") as stream:
        for seed in labs.SEEDS:
            for domain in labs.DOMAINS:
                model, router = restore(seed, domain, population(seed, domain, 0, 64),
                                        population(seed, domain, 100, 16), cache)
                rows = [r for s in population(seed, domain, 3000, 48)
                        for r in interventions(s, model, router)]
                for row in rows:
                    stream.write(json.dumps(row, allow_nan=False)+"\n")
                fit = fit_gates(rows)
                fits.append(dict(domain=domain, seed=seed, router=router.tolist(),
                                 model=fingerprint(model), **fit))
                print(domain, seed, fit["pairs"], fit["wins"], fit["losses"], flush=True)
    (output/"gates.json").write_text(json.dumps(fits, indent=2, allow_nan=False)+"\n")


def trace(s, seed, panel, model, arm, weights, timed):
    row = run(s, model, arm, weights, record=True)
    if row["receipts"] != timed["receipts"] or row["activation"] != timed["activation"]:
        raise ValueError("trace changed policy")
    total = 0.
    for step in row["steps"]:
        del step["full"]
        action = step["action"]
        if action == labs.STOP:
            total += labs.UTILITY_WEIGHTS["null_no_probe"] * int(row["null_no_probe"])
        elif action == labs.WAIT:
            total += labs.UTILITY_WEIGHTS["wait"]
        else:
            total += labs.UTILITY_WEIGHTS["hit" if step["hit"] else "false_probe"]
        step["utility"] = total
    if abs(total-row["utility"]) > 1e-8:
        raise AssertionError("receipt accounting drift")
    return dict(domain=s.domain, panel=panel, seed=seed, arm=arm, scenario=s.scenario_id,
                utility=row["utility"], steps=row["steps"])


def populations():
    train_folds = [labs.cases("train", seed+i, size)
                   for seed in labs.SEEDS for i, size in ((0, 64), (100, 16), (900, 64), (3000, 48))]
    checks = [labs.cases("heldout", seed+i, 20 if i >= 2400 else 48,
                         shifted=i in (300, 600, 800, 1100, 1300, 2500))
              for seed in labs.SEEDS
              for i in (*range(200, 900, 100), 1000, 1100, 1200, 1300, 2400, 2500)]
    test = {(seed, i): labs.cases("heldout", seed+i, 20, shifted=panel == "degraded")
            for seed in labs.SEEDS for i, panel in PANELS}
    audit = labs.assert_disjoint(*train_folds, *checks, *test.values())
    return test, audit


def routers(fits, seed, domain):
    own, = [f for f in fits if f["seed"] == seed and f["domain"] == domain]
    source, = [f for f in fits if f["seed"] == seed and f["domain"] != domain]
    gates = {name: np.array(w) for name, w in own["weights"].items()}
    gates["selective"] = np.array(own["router"])
    gates["transfer"] = np.array(source["weights"]["observer"])
    return own["model"], gates


def evaluate(output, cache):
    torch.set_num_threads(1)
    fits = json.loads((output/"gates.json").read_text())
    test, audit = populations()
    pooled, traces = {}, []
    with gzip.open(output/"episodes.jsonl.gz", "wt") as stream:
        for seed in labs.SEEDS:
            for d in labs.DOMAINS:
                model, router = restore(seed, d, population(seed, d, 0, 64),
                                        population(seed, d, 100, 16), cache)
                expected, gates = routers(fits, seed, d)
                if fingerprint(model) != expected or not np.array_equal(gates["selective"], router):
                    raise ValueError("incumbent mismatch")
                for n, panel in PANELS:
                    name = d+"_"+panel
                    for j, s in enumerate(s for s in test[seed, n] if s.domain == d):
                        k = j % len(ARMS)
                        arms = {}
                        for arm in ARMS[k:]+ARMS[:k]:
                            result = run(s, model, arm, gates.get(arm))
                            arms[arm] = result
                            for key in (name, d):
                                pooled.setdefault(key, {}).setdefault(arm, []).append(result)
                        incumbent = labs.run(s, "selective", model, None, router)
                        for key in ("activation", "receipts", "utility"):
                            if incumbent[key] != arms["selective"][key]:
                                raise ValueError("failed incumbent parity")
                        for arm in ("selective", "observer", "transfer"):
                            traces.append(trace(s, seed, panel, model, arm, gates[arm], arms[arm]))
                        stream.write(json.dumps(dict(seed=seed, panel=name, scenario=s.scenario_id,
                                                     arms=arms), allow_nan=False)+"\n")
                    print(name, seed, flush=True)
    report = dict(fits=fits, populations=audit, panels={}, paired={},
                  torch=str(torch.__version__), numpy=np.__version__)
    for name, arms in pooled.items():
        report["panels"][name] = {a: summary(rows) for a, rows in arms.items()}
        report["paired"][name] = labs.compare(arms, "observer")
    (output/"trace.json").write_text(json.dumps(traces, allow_nan=False)+"\n")
    (output/"summary.json").write_text(json.dumps(report, indent=2, allow_nan=False)+"\n")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("output", type=Path)
    p.add_argument("--cache", type=Path)
    p.add_argument("--evaluate-only", action="store_true")
    args = p.parse_args()
    if not args.evaluate_only:
        train(args.output, args.cache)
    evaluate(args.output, args.cache)
