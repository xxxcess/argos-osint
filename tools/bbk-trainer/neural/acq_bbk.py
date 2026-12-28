"""Meter evidence admission and selective neural ranking on BBK pools."""

import argparse, heapq, struct, json, time, hashlib, random
from pathlib import Path
import numpy as np
import torch
from resource_labs import (
    Allocator,
    Memory,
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


from price_run import persist
from price_stop import WEIGHTS
import tempfile


def escalate(prob, cpu_ms=7.0):
    # Ambiguity is a heuristic, not calibrated uplift. A neural call uses
    # the same already-open shortlist. The incremental charge is CPU only.
    if len(prob) < 2:
        return False
    best, second = sorted(prob, reverse=True)[:2]
    benefit = min(second, max(0.0, 0.25 - (best - second)))
    return benefit > 0.25 * WEIGHTS[0] * cpu_ms / 7.0


def reopen(prob, pending):
    # Quote BEFORE looking at the next frame. Pending arrivals reserve access.
    if pending:
        return True
    expected = max(prob, default=0.0)
    charge = 0.12 * (
        WEIGHTS[0] * 0.3 / 7
        + WEIGHTS[1] * (66 * (1 + len(prob)) + 1) / 600
        + WEIGHTS[2] * 4 / 4
    )
    return expected > charge


def collect(pool, model, rank, back, seed, arm, path, router=None, policy=None):
    from learn_bbk import reserve

    reserved = 0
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
    stats = [{} for _ in pool]
    estimates = [None] * size
    risk_mode = arm.startswith("risk_")
    if risk_mode and policy is None:
        raise ValueError("risk allocator required")
    declines = 0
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
        choices = [q for q in cs if q.action_id not in (WAIT, STOP)]
        screens += len(choices)
        prob = model.score([q.features[:8] for q in choices]) if choices else []
        stats[i] = {q.action_id: p for q, p in zip(choices, prob, strict=True)}
        if policy is not None:
            estimates[i] = policy.estimate(pool[i].domain, cs, history[i], stats[i])
        score = max(prob, default=0.0)
        if any(q.action_id == WAIT for q in cs):
            score = max(score, 0.35)
        m = memory[i]
        key = -score + 0.035 * max(0, m.n - 2 * m.hits)
        heapq.heappush(heap, (key, order[i], i))

    for i in range(size):
        push(i)
    limit = round(capacity * 0.75)
    while heap and spent < limit:
        special = (
            reserve(heap, visible, stats)
            if arm in ("reserve", "combined") and (spent + 1) % 10 == 0
            else None
        )
        if risk_mode:
            special = policy.allocate(heap, estimates, spent, limit, reserved)
        elif policy is not None and (spent + 1) % 5 == 0:
            special = policy.choose(heap, estimates)
        if special is None:
            _, _, i = heapq.heappop(heap)
        else:
            pos, probe = special
            _, _, i = heap.pop(pos)
            heapq.heapify(heap)
        ep = episodes[i]
        cs = visible[i]
        a = shared_gate(pool[i].domain, cs, history[i], fixed_work=True)
        if special is not None and a is None:
            a = probe
            reserved += 1
        scores = stats[i]
        learned_call = (
            arm in ("learned", "combined", "dynamic_nn")
            and a is None
            and router.buy(cs, scores)
        )
        if (
            learned_call
            or arm == "fixed75"
            or (arm in ("hybrid", "priced") and a is None and escalate(scores.values()))
        ):
            scores, states[i] = c.public_rank(
                rank,
                c.SPECS["moe"],
                cs,
                history[i],
                None if learned_call else states[i],
                b.observation_frame,
                back,
            )
            calls += 1
        else:
            states[i] = None
        if a is None:
            a = argmax(scores)
        hit = ep.step(a).hit
        history[i].append((a, hit))
        ledger.extend(struct.pack("<HB?", i, a, hit))
        if a != WAIT:
            memory[i].add(a, float(hit), hit)
            probes += 1
        spent += 1
        if (
            risk_mode
            or arm
            in (
                "priced",
                "learned",
                "reserve",
                "combined",
                "dynamic_nn",
                "dynamic",
                "open_stat",
            )
        ) and not ep.done:
            remaining = [p for k, p in stats[i].items() if k != a]
            if spent == limit or not reopen(
                remaining, any(q.action_id == WAIT for q in cs)
            ):
                declines += 1
                continue
        push(i)
    payload = b"".join(m.snapshot() for m in memory) + bytes(ledger)
    cpu = time.process_time_ns() - start
    elapsed = time.perf_counter_ns() - wall
    io, wait, stored, allocated = sorted(persist(path, payload) for _ in range(3))[1]
    families = {}
    for s, e, m in zip(pool, episodes, memory, strict=True):
        if not e.done:
            e.step(STOP)
        f = families.setdefault(s.family, [0, 0])
        f[0] += m.hits
        f[1] += e.metrics()["feasible_targets"]
    return dict(
        arm=arm,
        hits=sum(m.hits for m in memory),
        goal=sum(f[1] for f in families.values()),
        capacity=capacity,
        actions=spent,
        probes=probes,
        observations=seen + probes,
        obs_bytes=byte_count + probes,
        rank_calls=calls,
        screens=screens,
        declines=declines,
        reserved=reserved,
        cpu_ns=cpu + io,
        wall_ns=elapsed + wait,
        io_ns=io,
        stored=stored,
        allocated=allocated,
        families=families,
        sha256=hashlib.sha256(payload).hexdigest(),
    )


def run(args):
    from learn_bbk import Router

    torch.set_num_threads(1)
    torch.use_deterministic_algorithms(True)
    assert (
        hashlib.sha256(args.base.read_bytes()).hexdigest()
        == "cd0db67636d2ead0b251643c6c4a127b765a769d606f0b15f15ac4b7144ca01f"
    )
    back = b.load_checkpoint(args.base, b.COMBINED_VARIANT).eval().requires_grad_(False)
    model = Allocator.load(args.model)
    args.out.mkdir(parents=True, exist_ok=True)
    for rep in (range(8) if args.rep is None else [args.rep]):
        seed = 311000 + rep * 100
        train = cases("train", seed, 16)
        sets = {
            "fresh": cases("heldout", 812100 + rep * 2, 10),
            "shift": cases("heldout", 812101 + rep * 2, 10, shifted=True),
        }
        fit = cases("train", 984000 + rep, 10) if args.learn else ()
        assert_disjoint(train, cases("train", 811031, 64), fit, *sets.values())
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
            router = None
            arms = ("fixed75", "stat", "hybrid", "priced")
            if args.learn:
                arms = ("fixed75", "stat", "learned", "reserve", "combined")
                start = time.process_time_ns()
                router = Router.fit(
                    [s for s in fit if s.domain == domain], model, rank, back
                )
                fit_cpu = time.process_time_ns() - start
                dest = args.out / f"router-{rep}-{domain}.json"
                router.save(dest)
            work = [(panel, arm) for panel in sets for arm in arms]
            random.Random(seed).shuffle(work)
            with tempfile.TemporaryDirectory(dir=args.out) as temp:
                for panel, arm in work:
                    pool = [s for s in sets[panel] if s.domain == domain]
                    row = collect(
                        pool,
                        model,
                        rank,
                        back,
                        seed,
                        arm,
                        Path(temp) / "evidence",
                        router,
                    )
                    if arm in ("learned", "combined"):
                        row.update(
                            fit_cpu_ns=fit_cpu,
                            model_bytes=dest.stat().st_size,
                            fit_examples=router.examples,
                        )
                    rows.append(dict(row, domain=domain, rep=rep, panel=panel))
            print(rep, domain, flush=True)
        (args.out / f"bbk{rep}.json").write_text(json.dumps(rows))


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    for name in ("base", "model", "out", "cache"):
        p.add_argument("--" + name, type=Path, required=name != "cache")
    p.add_argument("--rep", type=int, choices=range(8))
    p.add_argument("--learn", action="store_true")
    run(p.parse_args())
