"""Dynamic BBK reserve. All family labels stay in supervised training or scoring."""

import argparse, hashlib, json, random, tempfile, time
from pathlib import Path
import numpy as np
import torch
from sklearn.linear_model import Ridge
from acq_bbk import collect
from learn_bbk import Router
from resource_labs import (
    Allocator,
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

ARMS = (
    "fixed75",
    "stat",
    "open_stat",
    "reserve",
    "dynamic",
    "learned",
    "combined",
    "dynamic_nn",
)
SPECIAL = {"sparse", "delayed", "drift", "missingness"}


def vector(q, p):
    strength, d, link, breadth, novelty, persist, quality, attr = q.features[:8]
    return [
        p,
        p * p,
        strength,
        d,
        link,
        breadth,
        novelty,
        persist,
        quality,
        attr,
        novelty * (1 - breadth),
        persist * breadth,
        d * persist,
        link * attr,
        quality * quality,
        (1 - quality) * link,
        d * novelty,
        d * d,
        link * link,
        persist * persist,
        novelty * novelty,
    ]


class Dynamic:
    def __init__(self, w, bias, n):
        self.w = w
        self.bias = bias
        self.n = n

    @classmethod
    def fit(cls, train, allocator):
        if not train or any(s.split != "train" for s in train):
            raise ValueError("train only")
        X, Y = [], []
        for s in train:
            ep = s.new_episode()
            seen = set()
            while not ep.done:
                new = [
                    q
                    for q in ep.observe()
                    if q.action_id not in (STOP, WAIT) and q.action_id not in seen
                ]
                if new:
                    scores = allocator.score([q.features[:8] for q in new])
                    for q, p in zip(new, scores, strict=True):
                        seen.add(q.action_id)
                        X.append(vector(q, p))
                        hit = int(s._items[q.action_id].target)
                        Y.append((hit - p, hit * int(s.family in SPECIAL)))
                ep.step(ep.control_action("systematic"))
        fit = Ridge(alpha=3).fit(X, Y)
        return cls(fit.coef_, fit.intercept_, len(X))

    def utilities(self, cs, scores):
        probes = [q for q in cs if q.action_id in scores]
        if not probes:
            return {}
        ids = [q.action_id for q in probes]
        ps = np.array([scores[k] for k in ids])
        correction, bonus = (
            np.asarray([vector(q, p) for q, p in zip(probes, ps, strict=True)])
            @ self.w.T
            + self.bias
        ).T
        utility = np.clip(ps + correction, 0, 1) + 0.35 * np.clip(bonus, 0, 1)
        return dict(zip(ids, utility, strict=True))

    def choose(self, heap, cache):
        # The scheduler's current statistical choice sets the opportunity cost.
        i = heap[0][2]
        if cache[i] is None:
            return None
        ordinary = cache[i][0]
        value, _, pos, probe = max(
            (
                (cache[j][1], -j, k, cache[j][2])
                for k, (_, _, j) in enumerate(heap)
                if cache[j] is not None
            )
        )
        if value <= ordinary + 0.025:
            return None
        return pos, probe

    def estimate(self, domain, cs, hist, scores):
        if not scores or shared_gate(domain, cs, hist, fixed_work=True) is not None:
            return None
        values = self.utilities(cs, scores)
        top = argmax(values)
        return values[argmax(scores)], values[top], top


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
        fit = cases("train", 1073000 + rep, 64)
        panels = {
            "fresh": cases("heldout", 812100 + 2 * rep, 10),
            "shift": cases("heldout", 812101 + 2 * rep, 10, shifted=True),
        }
        assert_disjoint(
            train,
            fit,
            cases("train", 811031, 64),
            cases("train", 984000 + rep, 10),
            *panels.values(),
        )
        rows = []
        for d in DOMAINS:
            if args.cache:
                weights, info = torch.load(
                    args.cache / f"tmp{rep}-{d}.pt",
                    map_location="cpu",
                    weights_only=True,
                )
                assert info["seed"] == seed
                rank = c.CalibratedSetAdapter(use_backbone=True).eval()
                rank.load_state_dict(weights)
            else:
                tr = c.training_trajectories(
                    [s for s in train if s.domain == d],
                    b.observation_frame,
                    back,
                    seed=seed,
                )
                rank, _ = c.fit_rank(tr, c.SPECS["moe"], seed)
            cfg = json.loads((args.routers / f"router-{rep}-{d}.json").read_text())
            cfg["weights"] = np.asarray(cfg["weights"])
            router = Router(**cfg)
            start = time.process_time_ns()
            policy = Dynamic.fit([s for s in fit if s.domain == d], model)
            ns = time.process_time_ns() - start
            dest = args.out / f"reserve-{rep}-{d}.json"
            dest.write_text(
                json.dumps(
                    dict(w=policy.w.tolist(), bias=policy.bias.tolist(), n=policy.n)
                )
            )
            work = [(panel, arm) for panel in panels for arm in ARMS]
            random.Random(seed).shuffle(work)
            with tempfile.TemporaryDirectory(dir=args.out) as tmp:
                for panel, arm in work:
                    pool = [s for s in panels[panel] if s.domain == d]
                    row = collect(
                        pool,
                        model,
                        rank,
                        back,
                        seed,
                        arm,
                        Path(tmp) / "answer",
                        router,
                        policy if arm.startswith("dynamic") else None,
                    )
                    if arm.startswith("dynamic"):
                        row.update(
                            fit_cpu_ns=ns,
                            model_bytes=dest.stat().st_size,
                            examples=policy.n,
                        )
                    rows.append(dict(row, domain=d, rep=rep, panel=panel))
            print(rep, d, flush=True)
        (args.out / f"bbk{rep}.json").write_text(json.dumps(rows))


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    for name in ("base", "model", "routers", "out", "cache"):
        ap.add_argument("--" + name, type=Path, required=name != "cache")
    run(ap.parse_args())
