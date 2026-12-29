"""Run BBK action allocation with lazy per-case neural inference."""

import cloud_telemetry
import argparse, csv, heapq
from pathlib import Path
import numpy as np
import torch
import two_labs_benchmark as b
import two_labs_controlled as c
from labs_scenarios import DOMAINS, STOP, WAIT
from controlled_rank_protocol import cases, assert_disjoint
from lab_decisions import argmax, shared_gate
from resource_policy import Allocator, Memory

BUDGETS = (1, 5, 10, 25, 50, 75, 100)


def evaluate(pool, model, rank, back, seed):
    episodes = [s.new_episode() for s in pool]
    size = len(pool)
    capacity = sum(s.budget for s in pool)
    history = [[] for _ in pool]
    memory = [Memory() for _ in pool]
    states = [None] * size
    heap = []
    order = np.random.default_rng(seed).permutation(size)
    calls = screens = spent = 0
    results = []

    def push(i):
        nonlocal screens
        if episodes[i].done:
            return
        if model is None:
            key = len(history[i])
        else:
            cs = episodes[i].observe()
            probes = [q.features[:8] for q in cs if q.action_id not in (WAIT, STOP)]
            screens += len(probes)
            score = max(model.score(probes), default=0.0) if probes else 0.0
            if any(q.action_id == WAIT for q in cs):
                score = max(score, 0.35)
            m = memory[i]
            # Diminishing returns for unsupported probes. A positive receipt
            # keeps a related case eligible without unbounded history storage.
            key = -score + 0.035 * max(0, m.n - 2 * m.hits)
        heapq.heappush(heap, (key, order[i], i))

    for i in range(size):
        push(i)
    for pct in BUDGETS:
        while spent < round(capacity * pct / 100):
            _, _, i = heapq.heappop(heap)
            ep = episodes[i]
            cs = ep.observe()
            action = shared_gate(pool[i].domain, cs, history[i], fixed_work=True)
            scores, states[i] = c.public_rank(
                rank,
                c.SPECS["moe"],
                cs,
                history[i],
                states[i],
                b.observation_frame,
                back,
            )
            calls += 1
            if action is None:
                action = argmax(scores)
            hit = ep.step(action).hit
            if cloud_telemetry.enabled():
                cloud_telemetry.lab(pool[i].domain, cs, action, scores,
                                    basis="Threshold" if action in (WAIT, STOP) else "Neural")
            history[i].append((action, hit))
            if action != WAIT:
                memory[i].add(action, float(hit), hit)
            spent += 1
            push(i)
        # The evaluator receives a copy, never a reference to live state.
        results.append((pct, spent, calls, screens, [m.snapshot() for m in memory]))
    assert all(e.done for e in episodes)
    truth = [e.metrics()["feasible_targets"] for e in episodes]
    for pct, spent, calls, screens, snap in results:
        assert calls == spent
        for i, blob in enumerate(snap):
            m = Memory.restore(blob)
            yield dict(
                case=pool[i].scenario_id,
                family=pool[i].family,
                budget=pct,
                hits=m.hits,
                targets=truth[i],
                probes=m.n,
                pool_actions=spent,
                pool_rank_calls=calls,
                pool_screen_scores=screens,
            )


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--base", type=Path, required=True)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--rep", type=int, required=True)
    args = p.parse_args()
    r = args.rep
    torch.set_num_threads(1)
    torch.use_deterministic_algorithms(True)
    back = b.load_checkpoint(args.base, b.COMBINED_VARIANT).eval().requires_grad_(False)
    seed = 311000 + r * 100
    train = cases("train", seed, 16)
    fit = cases("train", 811031, 64)
    fresh = cases("heldout", 812100 + r * 2, 10)
    shift = cases("heldout", 812101 + r * 2, 10, shifted=True)
    assert_disjoint(train, fit, fresh, shift)
    learned = {"linear": Allocator.fit(fit, False), "shared": Allocator.fit(fit)}
    args.out.mkdir(exist_ok=True, parents=True)
    learned["shared"].save(args.out / f"allocator{r}.json")
    rows = []
    for domain in DOMAINS:
        print(r, domain, flush=True)
        pop = [s for s in train if s.domain == domain]
        seq = c.training_trajectories(pop, b.observation_frame, back, seed=seed)
        rank, _ = c.fit_rank(seq, c.SPECS["moe"], seed)
        other = Allocator.fit([s for s in fit if s.domain != domain])
        for panel, pool in [("fresh", fresh), ("shift", shift)]:
            cases_d = [s for s in pool if s.domain == domain]
            for arm, model in dict(round_robin=None, transfer=other, **learned).items():
                for row in evaluate(cases_d, model, rank, back, seed):
                    rows.append(dict(rep=r, panel=panel, domain=domain, arm=arm, **row))
    with open(args.out / f"bbk{r}.csv", "w", newline="") as out:
        w = csv.DictWriter(out, fieldnames=list(rows[0]))
        w.writeheader()
        w.writerows(rows)


if __name__ == "__main__":
    main()
