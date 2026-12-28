"""Learn when to change the opening graph in the offline BBK labs."""
import argparse
from collections import Counter
import gzip
import json
from pathlib import Path
from time import process_time_ns

import numpy as np
import torch

import labs
from parallel_labs import Parallel, fingerprint, fit_local
from topology_labs import Conditional, summary
from topology_labs_transfer import restore
from topology_opening import ARMS as GRAPHS

DYNAMIC = ("opening", "unrestricted", "reorganize")
ARMS = ("selective", *GRAPHS, "learned", *DYNAMIC)
PANELS = ((2400, "fresh"), (2500, "degraded"))


def survey(x, legal, edges):
    """Same first-frame features as topology_opening, from the online frame."""
    cues = x[:labs.WAIT, :8][legal[:labs.WAIT]]
    if not len(cues):
        return np.r_[1., np.zeros(19)]
    degree = edges.sum(1)
    return np.r_[1., len(cues)/labs.WAIT, degree.mean()/labs.WAIT,
                 degree.max()/labs.WAIT, cues.mean(0), cues.std(0)]


def evidence(x, legal, edges, prev, prior):
    show = legal[:labs.WAIT]
    degree = edges.sum(1)
    arrivals, related, last_hit = 0, False, None
    if prior is not None:
        old_show, old_edges = prior
        arrivals = int((show & ~old_show).sum())
        left = old_show & ~show
        if left.any():
            last_hit = bool(prev[-2])
            related = bool(old_edges[:labs.WAIT, :labs.WAIT][left][:, show].any())
    return dict(visible=int(show.sum()), arrivals=arrivals, peers=int(edges.sum()//2),
                max_degree=int(degree.max()), related=related, last_hit=last_hit,
                pending=float(x[labs.STOP, 13]))


def features(x, obs, initial, previous, e):
    return np.r_[obs, obs[1:]-initial[1:], obs[1:]-previous[1:],
                 x[labs.STOP, 9:14], e["arrivals"]/4, float(e["related"]),
                 float(e["last_hit"] is True), float(e["last_hit"] is False)]


def distinct(a, b, e):
    return e["max_degree"] >= (1 if "disconnected" in (a, b) else 2)


def fit_gate(rows, cases):
    """Use only matched histories from the earlier development panels."""
    samples = {(a, b): [] for i, a in enumerate(GRAPHS) for b in GRAPHS[i+1:]}
    for row in rows:
        s = cases[row["scenario"]]
        if not (s.scenario_id.startswith(f"{row['seed']+1200}/") or
                s.scenario_id.startswith(f"{row['seed']+1300}/")):
            raise ValueError("development panels only")
        for (a, b), data in samples.items():
            r, q = row["arms"][a], row["arms"][b]
            ep = s.new_episode()
            prev = np.zeros(labs.FEATURE_DIM+2, dtype=np.float32)
            prior = None
            for left, right in zip(r["receipts"], q["receipts"]):
                cs = ep.observe()
                x, legal, edges, _ = labs.frame(cs, prev)
                obs = survey(x, legal, edges)
                if prior is None:
                    initial = obs
                else:
                    e = evidence(x, legal, edges, prev, prior)
                    if distinct(a, b, e):
                        data.append((features(x, obs, initial, previous, e),
                                     q["utility"]-r["utility"]))
                if left["action"] != right["action"]:
                    break
                result = ep.step(left["action"])
                if left != right or result.hit != left["hit"] or result.work != left["work"]:
                    raise ValueError("unaligned development receipt")
                prev = labs.receipt(cs, result)
                prior, previous = (legal[:labs.WAIT], edges), obs
    weights, support = {}, {}
    for (a, b), data in samples.items():
        x, y = map(np.asarray, zip(*data))
        penalty = np.eye(x.shape[1])*4.
        penalty[0, 0] = 0.
        w = np.linalg.solve(x.T @ x + penalty, x.T @ y)
        weights[a, b], weights[b, a] = w, -w
        support[a+"_"+b] = dict(prefixes=len(y), consequential=int((np.abs(y)>1e-8).sum()),
                                coefficients=w.tolist())
    return weights, support


def choose(mode, current, old, cooldown, e, score):
    """A different return threshold and cooldown avoid immediate reversals."""
    if mode == "opening":
        return current, "opening held", None, None
    if mode == "reorganize":
        if cooldown:
            return current, "cooldown", None, None
        if not (e["arrivals"] or e["related"]):
            return current, "no new related evidence", None, None
    options = [a for a in GRAPHS if a != current and distinct(current, a, e)]
    if not options:
        return current, "identical visible edges", None, None
    delta = score(options)
    margins = [0. if mode == "unrestricted" else .05 if a == old else .02 for a in options]
    best = int(np.argmax(np.asarray(delta)-margins))
    gain, threshold = float(delta[best]), margins[best]
    if gain <= threshold:
        return current, "gain below margin", gain, threshold
    reason = ("new arrivals" if e["arrivals"] else
              "related receipt" if e["related"] else "positive gain")
    return options[best], reason, gain, threshold


class Gate:
    """Route a single observer. GRU state stays with the episode on every switch."""

    def __init__(self, actors, mode, opening, weights, record=True):
        self.actors, self.mode = actors, mode
        self.plan = actors["parallel"].plan
        self.opening, self.weights = opening, weights
        self.graph = self.old = self.prior = None
        self.cooldown = False
        self.trace = [] if record else None

    def perceive(self, x, legal, adjacency, prev, state=None):
        if self.mode == "opening" and self.trace is None:
            if self.graph is None:
                obs = survey(x[0, 0].numpy(), legal[0, 0].numpy(), adjacency[0, 0].numpy())
                self.graph = GRAPHS[int(np.argmax(obs @ self.opening))]
            return self.actors[self.graph].perceive(x, legal, adjacency, prev, state)
        frame, mask, edges, receipt = (v[0, 0].numpy() for v in (x, legal, adjacency, prev))
        e = evidence(frame, mask, edges, receipt, self.prior)
        obs = survey(frame, mask, edges)
        current = self.graph
        if current is None:
            self.initial = obs
            self.graph = GRAPHS[int(np.argmax(obs @ self.opening))]
            reason, gain, threshold = "opening survey", None, None
        else:
            def score(options):
                z = features(frame, obs, self.initial, self.previous, e)
                return [z @ self.weights[current, a] for a in options]

            self.graph, reason, gain, threshold = choose(
                self.mode, current, self.old, self.cooldown, e, score)
        changed = current is not None and current != self.graph
        if changed:
            self.old = current
        self.cooldown = changed
        self.prior, self.previous = (mask[:labs.WAIT], edges), obs
        if self.trace is not None:
            self.trace.append(dict(step=len(self.trace)+1, graph=self.graph, previous_graph=current,
                                   changed=changed, reason=reason, gain=gain, threshold=threshold,
                                   evidence=e))
        return self.actors[self.graph].perceive(x, legal, adjacency, prev, state)


def finish(row, trace):
    total = 0.
    for t, receipt in zip(trace, row["receipts"], strict=True):
        action = receipt["action"]
        if action == labs.STOP:
            total += labs.UTILITY_WEIGHTS["null_no_probe"] * int(row["null_no_probe"])
        elif action == labs.WAIT:
            total += labs.UTILITY_WEIGHTS["wait"]
        else:
            total += labs.UTILITY_WEIGHTS["hit" if receipt["hit"] else "false_probe"]
        t.update(receipt, utility=total)
    if abs(total-row["utility"]) > 1e-7:
        raise AssertionError("trace utility drift")
    row.update(steps=trace, switches=sum(t["changed"] for t in trace),
               evaluated=sum(t["gain"] is not None for t in trace))


def measure(s, name, actors, router, opening, weights, record=True):
    start = process_time_ns()
    actor = Gate(actors, name, opening, weights, record) if name in DYNAMIC else actors[name]
    init = process_time_ns()-start
    row = labs.run(s, "selective", actor, None, router)
    row["episode_cpu_ms"] = (process_time_ns()-start)/1e6
    row["latency"][0] += init / 1e6
    if name in DYNAMIC and record:
        finish(row, actor.trace)
    return row


def metrics(rows):
    result = summary(rows)
    if "steps" in rows[0]:
        result.update(switches=sum(r["switches"] for r in rows),
                      changed_episodes=sum(bool(r["switches"]) for r in rows),
                      rescored=sum(r["evaluated"] for r in rows),
                      causes=Counter(t["reason"] for r in rows for t in r["steps"]))
    return result


def experiment(previous, output, cache=None):
    torch.set_num_threads(1)
    output.mkdir(exist_ok=True, parents=True)
    gates = json.loads((previous/"opening.json").read_text())
    references = json.loads((previous/"summary.json").read_text())["fits"]
    with gzip.open(previous/"confirmation/episodes.jsonl.gz", "rt") as f:
        development = [json.loads(line) for line in f]
    old = [labs.cases("train", s+n, size) for s in labs.SEEDS
           for n, size in ((0, 64), (100, 16), (900, 64))]
    prior = [labs.cases("heldout", s+n, 48, shifted=n in (300, 600, 800, 1100, 1300))
             for s in labs.SEEDS for n in range(200, 1400, 100) if n != 900]
    test = {(s, n): labs.cases("heldout", s+n, 20, shifted=n == 2500)
            for s in labs.SEEDS for n, _ in PANELS}
    checks = labs.assert_disjoint(*old, *prior, *test.values())
    known = {s.scenario_id: s for pop in prior for s in pop}
    report = dict(fits=[], populations=[p["content_sha256"] for p in checks], panels={}, paired={})
    pooled, traces = {}, []
    with gzip.open(output/"episodes.jsonl.gz", "wt") as stream:
        for seed in labs.SEEDS:
            for domain in labs.DOMAINS:
                train, cal = ([s for s in labs.cases("train", seed+n, size) if s.domain == domain]
                              for n, size in ((0, 64), (100, 16)))
                base, router = restore(seed, domain, train, cal, cache)
                local = fit_local(train, base, seed)
                ref = next(v for v in references if v["domain"] == domain and v["seed"] == seed)
                if (ref["base_hash"], ref["local_hash"], ref["router"]) != (
                        fingerprint(base), fingerprint(local), router.tolist()):
                    raise ValueError("baseline mismatch")
                actors = dict(selective=base, parallel=Parallel(base, local, "parallel"))
                for a in ("disconnected", "nearest", "learned"):
                    actors[a] = Conditional(base, local, a, torch.tensor(ref["selector"]))
                opening = np.array(gates[domain]["fits"][f"opening_{seed}"]["coef"])
                rows = [r for r in development if r["seed"] == seed and
                        known[r["scenario"]].domain == domain]
                if len(rows) != 576 or len({r["scenario"] for r in rows}) != 576:
                    raise ValueError("incomplete development panel")
                weights, support = fit_gate(rows, known)
                report["fits"].append(dict(seed=seed, domain=domain, training=support,
                    opening=opening.tolist(), base_hash=fingerprint(base), local_hash=fingerprint(local)))
                for n, panel in PANELS:
                    key = domain+"_"+panel
                    for j, s in enumerate(e for e in test[seed, n] if e.domain == domain):
                        results = {}
                        k = j % len(ARMS)
                        for a in ARMS[k:] + ARMS[:k]:
                            row = measure(s, a, actors, router, opening, weights)
                            results[a] = row
                            for group in (key, domain):
                                pooled.setdefault(group, {}).setdefault(a, []).append(row)
                            if a in DYNAMIC:
                                traces.append(dict(domain=domain, panel=panel, seed=seed, arm=a,
                                    scenario=s.scenario_id, utility=row["utility"], steps=row["steps"]))
                        stream.write(json.dumps(dict(scenario=s.scenario_id, panel=key, seed=seed,
                                                     arms=results), allow_nan=False)+"\n")
                    print(seed, key, "complete", flush=True)
    for key, arms in pooled.items():
        report["panels"][key] = {a: metrics(v) for a, v in arms.items()}
        report["paired"][key] = labs.compare(arms, "reorganize")
    (output/"trace.json").write_text(json.dumps(traces, allow_nan=False)+"\n")
    (output/"summary.json").write_text(json.dumps(report, indent=2, allow_nan=False)+"\n")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("previous", type=Path)
    p.add_argument("output", type=Path)
    p.add_argument("--cache", type=Path)
    args = p.parse_args()
    experiment(args.previous, args.output, args.cache)
