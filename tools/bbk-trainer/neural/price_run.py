"""Measured, paired prefix replay. The decision function cannot access scoring labels."""

from pathlib import Path
import json, os, time, tempfile, argparse, hashlib, random
from collections import defaultdict
from dataclasses import replace
import pandas as pd
import numpy as np
from price_stop import Policy, Public, BUDGETS, PRICES, source, family, plateau


def public(r):
    return Public(
        r["pct"],
        r["capacity"],
        r["hits"] + r["errors"],
        r["targets_read"],
        r["cpu_ns"],
        r["obs_bytes"],
        len(r["payload"]),
    )


def value(r):
    # Verified discovery fraction with a false-alert debit on streams.
    return (r["hits"] - 0.25 * r["errors"]) / r["goal"]


def load(root):
    groups = defaultdict(list)
    for p in [root / "real.json"] + [root / f"bbk{i}.json" for i in range(8)]:
        for r in json.loads(p.read_text()):
            r["payload"] = bytes.fromhex(r["payload"])
            k = (
                r["domain"],
                r.get("panel", "real"),
                r["rep"],
                r.get(
                    "arm",
                    "protected" if family(r["domain"]) == "table" else "chronological",
                ),
            )
            groups[k].append(r)
    for k, seq in groups.items():
        assert tuple(x["pct"] for x in seq) == BUDGETS
        assert len({x["goal"] for x in seq}) == 1 and seq[0]["goal"] > 0
        for field in [
            "cpu_ns",
            "wall_ns",
            "hits",
            "obs_bytes",
            "observations",
            "targets_read",
        ]:
            assert all(a[field] <= b[field] for a, b in zip(seq, seq[1:]))
    return groups


def train(groups, d):
    kind = family(d)
    examples = []
    sources = set()
    for (dom, panel, rep, arm), seq in groups.items():
        if family(dom) != kind:
            continue
        if kind == "bbk":
            if panel != "fit":
                continue
        elif source(d) == source(dom):
            continue
        sources.add(dom)
        examples.append(([public(x) for x in seq], [value(x) for x in seq]))
    return Policy.fit(kind, examples), sorted(sources)


def persist(path, payload):
    a = time.process_time_ns()
    b = time.perf_counter_ns()
    with path.open("wb") as f:
        f.write(payload)
        f.flush()
        os.fsync(f.fileno())
    stat = path.stat()
    cpu = time.process_time_ns() - a
    wall = time.perf_counter_ns() - b
    if path.read_bytes() != payload:
        raise ValueError("checkpoint mismatch")
    return cpu, wall, stat.st_size, stat.st_blocks * 512


def stop(path, method, policy, price):
    if method.startswith("fixed"):
        return BUDGETS.index(int(method[5:])), 0, 0
    t = time.process_time_ns()
    w = time.perf_counter_ns()
    prefix = []
    for i, r in enumerate(path):
        prefix.append(public(r))
        more = plateau(prefix) if method == "plateau" else policy.choose(prefix, price)
        if not more:
            break
    return i, time.process_time_ns() - t, time.perf_counter_ns() - w


def evaluate(root):
    groups = load(root)
    outputs = []
    io_log = []
    training = []
    models = {}
    for d in sorted(set(k[0] for k in groups)):
        key = "bbk" if family(d) == "bbk" else source(d)
        if key in models:
            continue
        a = time.process_time_ns()
        w = time.perf_counter_ns()
        model, sources = train(groups, d)
        raw = model.dump()
        models[key] = Policy(**json.loads(raw))
        training.append(
            dict(
                model=key,
                sources=" ".join(sources),
                cpu_ns=time.process_time_ns() - a,
                wall_ns=time.perf_counter_ns() - w,
                model_bytes=len(raw),
                cpu_ref=model.scale[0],
                input_ref=model.scale[1],
                retained_ref=model.scale[2],
            )
        )
        (root / f"stop-{key}.json").write_bytes(raw)
    pd.DataFrame(training).to_csv(root / "fits.csv", index=False)
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        dest = Path(tmp) / "answer.bin"
        rng = random.Random(21037)
        for (d, panel, rep, arm), seq in groups.items():
            if panel == "fit":
                continue
            model = models["bbk" if family(d) == "bbk" else source(d)]
            methods = [("fixed" + str(b), 0.0) for b in BUDGETS] + [("plateau", 0.0)]
            if arm != "round_robin":
                methods += list(PRICES.items())
            writes = {}
            rng.shuffle(methods)
            for method, price in methods:
                i, pcpu, pwall = stop(seq, method, model, price)
                r = seq[i]
                # Same bytes at the same prefix get the same paired I/O charge.
                if i not in writes:
                    trials = [persist(dest, r["payload"]) for _ in range(3)]
                    for attempt, (ct, wt, logical, disk) in enumerate(trials):
                        io_log.append(
                            dict(
                                domain=d,
                                panel=panel,
                                rep=rep,
                                arm=arm,
                                pct=r["pct"],
                                attempt=attempt,
                                cpu_ns=ct,
                                wall_ns=wt,
                                logical=logical,
                                disk=disk,
                            )
                        )
                    writes[i] = sorted(trials, key=lambda x: x[0])[1]
                io_cpu, io_wall, retained, allocated = writes[i]
                cpu_ns = r["cpu_ns"] + pcpu + io_cpu
                wall_ns = r["wall_ns"] + pwall + io_wall
                u = replace(public(r), cpu_ns=cpu_ns, retained=retained)
                cost = model.cost(u)
                outputs.append(
                    dict(
                        domain=d,
                        panel=panel,
                        rep=rep,
                        arm=arm,
                        method=method,
                        pct=r["pct"],
                        hits=r["hits"],
                        goal=r["goal"],
                        errors=r["errors"],
                        recall=r["hits"] / r["goal"],
                        quality=r["quality"],
                        value=value(r),
                        observations=r["observations"],
                        targets_read=r["targets_read"],
                        obs_bytes=r["obs_bytes"],
                        retained=retained,
                        allocated=allocated,
                        rank_calls=r.get("rank_calls", 0),
                        screens=r.get("screens", 0),
                        cpu_ms=cpu_ns / 1e6,
                        wall_ms=wall_ns / 1e6,
                        policy_cpu_us=pcpu / 1e3,
                        write_cpu_us=io_cpu / 1e3,
                        write_wall_us=io_wall / 1e3,
                        cost=cost,
                        **{
                            "utility_" + name: value(r) - p * cost
                            for name, p in PRICES.items()
                        },
                    )
                )
    pd.DataFrame(io_log).to_csv(root / "io.csv", index=False)
    df = pd.DataFrame(outputs)
    df.to_csv(root / "decisions.csv", index=False)
    keys = ["domain", "panel", "arm", "method"]
    df.drop(columns="rep").groupby(keys).mean().to_csv(root / "summary.csv")
    compare = df[df.arm != "round_robin"].pivot(
        index=["domain", "panel", "rep"], columns="method", values="pct"
    )
    print(
        "Price ordering violations with measured timing",
        (
            (compare.evidence < compare.balanced) | (compare.balanced < compare.frugal)
        ).sum(),
    )
    print(len(df), "verified checkpoints")


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("root", type=Path)
    p.add_argument("--collect-real", action="store_true")
    args = p.parse_args()
    if args.collect_real:
        from price_real import traces

        args.root.mkdir(exist_ok=True, parents=True)
        (args.root / "real.json").write_text(
            json.dumps([dict(r, payload=r["payload"].hex()) for r in traces()])
        )
    else:
        evaluate(args.root)
