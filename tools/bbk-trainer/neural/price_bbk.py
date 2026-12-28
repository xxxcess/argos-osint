"""Collect prefix costs on actual BBK ranker calls. One CPU thread per run."""

import argparse, heapq, struct, json, time, hashlib, random
from pathlib import Path
import numpy as np
import torch
from resource_labs import (
    Allocator,
    Memory,
    BUDGETS,
    DOMAINS,
    b,
    c,
    cases,
    assert_disjoint,
    STOP,
    WAIT,
    shared_gate,
    argmax,
)


def collect(pool, model, rank, back, seed):
    start = time.process_time_ns()
    wall = time.perf_counter_ns()
    episodes = [s.new_episode() for s in pool]
    size = len(pool)
    capacity = sum(s.budget for s in pool)
    history = [[] for _ in pool]
    memory = [Memory() for _ in pool]
    states = [None] * size
    heap = []
    order = np.random.default_rng(seed).permutation(size)
    calls = screens = spent = probes = seen = byte_count = 0
    results = []
    ledger = bytearray()
    visible = [None] * size

    def push(i):
        nonlocal screens, seen, byte_count
        if episodes[i].done:
            return
        cs = episodes[i].observe()
        visible[i] = cs
        # One wire record per public candidate, including STOP and WAIT.
        for q in cs:
            byte_count += len(struct.pack("<bb16f", q.action_id, q.group, *q.features))
        seen += len(cs)
        if model is None:
            key = len(history[i])
        else:
            x = [q.features[:8] for q in cs if q.action_id not in (WAIT, STOP)]
            screens += len(x)
            score = max(model.score(x), default=0.0) if x else 0.0
            if any(q.action_id == WAIT for q in cs):
                score = max(score, 0.35)
            m = memory[i]
            key = -score + 0.035 * max(0, m.n - 2 * m.hits)
        heapq.heappush(heap, (key, order[i], i))

    for i in range(size):
        push(i)
    for pct in BUDGETS:
        while spent < round(capacity * pct / 100):
            _, _, i = heapq.heappop(heap)
            ep = episodes[i]
            cs = visible[i]
            a = shared_gate(pool[i].domain, cs, history[i], fixed_work=True)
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
            if a is None:
                a = argmax(scores)
            hit = ep.step(a).hit
            history[i].append((a, hit))
            ledger.extend(struct.pack("<HB?", i, a, hit))
            if a != WAIT:
                memory[i].add(a, float(hit), hit)
                probes += 1
            spent += 1
            push(i)
        payload = b"".join(m.snapshot() for m in memory) + bytes(ledger)
        results.append(
            dict(
                pct=pct,
                hits=sum(m.hits for m in memory),
                capacity=capacity,
                targets_read=spent,
                probes=probes,
                observations=seen + probes,
                obs_bytes=byte_count + probes,
                rank_calls=calls,
                screens=screens,
                payload=payload,
                errors=0,
                cpu_ns=time.process_time_ns() - start,
                wall_ns=time.perf_counter_ns() - wall,
            )
        )
    assert all(e.done for e in episodes)
    truth = sum(e.metrics()["feasible_targets"] for e in episodes)
    for row in results:
        yield dict(row, goal=truth, quality=row["hits"] / truth)


def run(args):
    torch.set_num_threads(1)
    torch.use_deterministic_algorithms(True)
    assert (
        hashlib.sha256(args.base.read_bytes()).hexdigest()
        == "cd0db67636d2ead0b251643c6c4a127b765a769d606f0b15f15ac4b7144ca01f"
    )
    back = b.load_checkpoint(args.base, b.COMBINED_VARIANT).eval().requires_grad_(False)
    model = Allocator.load(args.model)
    args.out.mkdir(parents=True, exist_ok=True)
    for rep in range(8):
        seed = 311000 + rep * 100
        train = cases("train", seed, 16)
        sets = {
            "fit": cases("train", 955000 + rep, 10),
            "fresh": cases("heldout", 812100 + rep * 2, 10),
            "shift": cases("heldout", 812101 + rep * 2, 10, shifted=True),
        }
        assert_disjoint(train, cases("train", 811031, 64), *sets.values())
        rows = []
        for domain in DOMAINS:
            if args.cache:
                weights, info = torch.load(
                    args.cache / f"tmp{rep}-{domain}.pt",
                    map_location="cpu",
                    weights_only=True,
                )
                assert info["seed"] == seed
                rank = c.CalibratedSetAdapter(use_backbone=True).eval()
                rank.load_state_dict(weights)
            else:
                tr = c.training_trajectories(
                    [s for s in train if s.domain == domain],
                    b.observation_frame,
                    back,
                    seed=seed,
                )
                rank, _ = c.fit_rank(tr, c.SPECS["moe"], seed)
            work = [
                (panel, arm)
                for panel in sets
                for arm in (["shared"] if panel == "fit" else ["shared", "round_robin"])
            ]
            random.Random(seed).shuffle(work)
            for panel, arm in work:
                pool = [s for s in sets[panel] if s.domain == domain]
                for row in collect(
                    pool, model if arm == "shared" else None, rank, back, seed
                ):
                    row["payload"] = row["payload"].hex()
                    rows.append(dict(row, domain=domain, rep=rep, panel=panel, arm=arm))
            print(rep, domain, flush=True)
        (args.out / f"bbk{rep}.json").write_text(json.dumps(rows))


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    for name in ("base", "model", "out", "cache"):
        p.add_argument("--" + name, type=Path, required=name != "cache")
    run(p.parse_args())
