"""Paired cross-domain reserve transfer with frozen statistical exploitation."""

from pathlib import Path
import argparse, json, time, tempfile, random
from math import ceil
import numpy as np
import pandas as pd
from risk_policy import fit_policies
from acq_bbk import collect
from dyn_bbk import Dynamic
from resource_labs import Allocator, cases, DOMAINS, assert_disjoint, shared_gate


class Protected:
    def __init__(self, policy):
        self.policy = policy
        self.distinct = set()
        self.possible = None

    def estimate(self, domain, cs, hist, scores):
        if not scores or shared_gate(domain, cs, hist, fixed_work=True) is not None:
            return None
        qs = [q for q in cs if q.action_id in scores]
        values = self.policy.risk([q.features[:8] for q in qs])
        k = int(values.argmax())
        return float(values[k]), qs[k].action_id, len(hist)

    def allocate(self, heap, cache, spent, limit, used):
        floor = self.policy.quota(limit, 0)
        mandatory = len(self.distinct) < floor
        if used >= self.policy.quota(limit, 1):
            return None
        options = [
            (cache[i][0], -i, pos, cache[i][1])
            for pos, (_, _, i) in enumerate(heap)
            if cache[i] is not None
            and (not mandatory or (i not in self.distinct and cache[i][2] == 0))
        ]
        if self.possible is None:
            self.possible = len(options)
            if self.possible < floor:
                raise ValueError("insufficient eligible cases for protected coverage")
        if not options:
            return None
        risk, neg, pos, probe = max(options)
        if mandatory:
            self.distinct.add(-neg)
        elif used >= self.policy.quota(limit, risk) or spent % 3 or -neg == heap[0][2]:
            return None
        return pos, probe


def run(out, prior, model):
    out.mkdir(parents=True, exist_ok=True)
    start = time.process_time_ns()
    fits = fit_policies()
    cost = time.process_time_ns() - start
    for name, fit in fits.items():
        fit.model.save(out / f"{name}.json")
    (out / "training.json").write_text(json.dumps(dict(cpu_ns=cost, seed=1124000)))
    ordinary = Allocator.load(model)
    rows = []
    for rep in range(8):
        previous = json.loads((prior / f"bbk{rep}.json").read_text())
        seed = 311000 + 100 * rep
        for panel in ("fresh", "shift"):
            shifted = panel == "shift"
            pop = cases("heldout", 812100 + rep * 2 + int(shifted), 10, shifted=shifted)
            assert_disjoint(pop, cases("train", 1124000, 96))
            for d in DOMAINS:
                pool = [s for s in pop if s.domain == d]
                cfg = json.loads((prior / f"reserve-{rep}-{d}.json").read_text())
                baseline = Dynamic(
                    np.asarray(cfg["w"]), np.asarray(cfg["bias"]), cfg["n"]
                )
                arms = [
                    "stat",
                    "open_stat",
                    "reserve",
                    "dynamic",
                    *["risk_" + a for a in fits],
                ]
                random.Random(seed).shuffle(arms)
                with tempfile.TemporaryDirectory(dir=out) as tmp:
                    for arm in arms:
                        protected = arm.startswith("risk_")
                        policy = (
                            Protected(fits[arm[5:]])
                            if protected
                            else baseline if arm == "dynamic" else None
                        )
                        r = collect(
                            pool,
                            ordinary,
                            None,
                            None,
                            seed,
                            arm,
                            Path(tmp) / "out",
                            policy=policy,
                        )
                        assert (
                            r["actions"] == round(0.75 * r["capacity"])
                            and r["rank_calls"] == 0
                        )
                        if protected:
                            floor = ceil(r["actions"] / 10)
                            assert (
                                len(policy.distinct)
                                == floor
                                <= r["reserved"]
                                <= ceil(3 * r["actions"] / 10)
                            )
                            r.update(guaranteed=floor, eligible=policy.possible)
                        else:
                            (ref,) = [
                                x
                                for x in previous
                                if (x["arm"], x["domain"], x["panel"])
                                == (arm, d, panel)
                            ]
                            assert r["sha256"] == ref["sha256"]
                        rows.append(dict(r, domain=d, panel=panel, rep=rep))
        print(rep, flush=True)
    (out / "bbk.json").write_text(json.dumps(rows))
    data = []
    for r in rows:
        for f, (h, g) in dict(r["families"], all=[r["hits"], r["goal"]]).items():
            if g:
                data.append(
                    dict(
                        domain=r["domain"],
                        panel=r["panel"],
                        arm=r["arm"],
                        rep=r["rep"],
                        family=f,
                        hits=h,
                        goal=g,
                    )
                )
    df = pd.DataFrame(data)
    summary = df.groupby(["domain", "arm", "family"])[["hits", "goal"]].sum()
    summary["recall"] = summary.hits / summary.goal
    summary.to_csv(out / "recall.csv")
    costs = (
        pd.DataFrame(rows)
        .groupby(["domain", "arm"])[
            [
                "hits",
                "goal",
                "actions",
                "probes",
                "reserved",
                "cpu_ns",
                "wall_ns",
                "obs_bytes",
                "observations",
                "stored",
                "allocated",
            ]
        ]
        .sum()
    )
    costs["recall"] = costs.hits / costs.goal
    costs.to_csv(out / "cost.csv")
    print(costs.to_string())


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    for name in ("out", "prior", "model"):
        p.add_argument("--" + name, type=Path, required=True)
    run(**vars(p.parse_args()))
