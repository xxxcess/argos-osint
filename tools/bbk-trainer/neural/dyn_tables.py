"""Learn the exploration allocation from matched candidate batches on other tables."""

from pathlib import Path
from tempfile import TemporaryDirectory
from time import process_time_ns as cpu
import argparse
import pickle

import numpy as np
import pandas as pd
from sklearn.linear_model import Ridge
from sklearn.pipeline import make_pipeline
from sklearn.preprocessing import StandardScaler

from learn_tables import (
    Reader,
    hidden,
    extra,
    cues,
    pick,
    side_info,
    Memory,
    pack,
    tables,
    RATE,
    STEPS,
    train,
    persist,
    path,
)

FRACTIONS = (0.0, 0.1, 0.2, 0.4, 0.6)
MODES = ("fixed75", "stat", "reserve", "priced", "dynamic", "dynamic_priced", "direct")


def dynamic_path(
    data, seed, rank=None, gate=None, policy=None, examples=None, trace=None
):
    src, block, weather = data
    assert not weather
    rd = Reader()
    n = len(src) // 8
    mask = np.full(n, -1, np.int8)
    mem, ref = Memory(), Memory()
    calls = screen = reserved = quote = nn_cpu = gate_cpu = policy_cpu = 0

    def probe(ids, base=False):
        for i in ids:
            assert mask[i] < 0
            v, hit = hidden(rd, src, i, weather is not None)
            mask[i] = hit
            mem.add(i, v, hit)
            if base:
                ref.add(i, v, hit)

    side = side_info(rd, n, weather)
    rng = np.random.default_rng(seed)
    order = rng.permutation(n)
    hold = round(n * 0.1)
    visited = 0
    for pct in STEPS:
        cap = round(n * pct / 100)
        end = min(hold, round(0.4 * cap))
        probe(order[visited:end], True)
        visited = end
        ids = order[hold:]
        ids = ids[mask[ids] < 0]
        need = cap - mem.n - mem.missing
        explore = round(0.2 * need) if end == hold else 0
        focus = need - explore
        cheap, x = cues(ids, mask, block, side)
        screen += len(ids)
        t = cpu()
        info = [
            pct / 100,
            focus / len(ids),
            mem.hits / (mem.n + mem.missing),
            ref.hits / (ref.n + ref.missing),
            cheap.std(),
            x[:, 4].mean(),
            x[:, 4].std(),
            x[:, 5].mean(),
        ]
        if examples is not None:
            # Training only. Read each cell in the candidate union once.
            # Hold exploration order, candidate pool and focus size fixed.
            assert policy is None and gate is None
            supports = pick(x[:, 4], focus)
            scores = pick(cheap, focus)
            labels = {}
            scorer = Reader()
            outcomes = []
            for frac in FRACTIONS:
                k = round(frac * focus)
                front = supports[:k]
                back = scores[~np.isin(scores, front)][: focus - k]
                choices = np.r_[front, back]
                assert len(choices) == focus
                for j in choices:
                    if j not in labels:
                        labels[j] = hidden(scorer, src, ids[j], weather is not None)[1]
                outcomes.append(sum(labels[j] for j in choices))
            examples.append((info, (np.asarray(outcomes) - outcomes[0]) / focus))
            # Roll forward a randomized action, independent of counterfactual labels.
            action = rng.integers(len(FRACTIONS))
        else:
            action = int(np.argmax(policy[0] @ info + policy[1]))
        frac = FRACTIONS[action]
        reserve = round(focus * frac)
        policy_cpu += cpu() - t
        if trace is not None:
            trace.append(dict(pct=pct, fraction=frac, focus=focus, reserved=reserve))
        if reserve:
            idx = pick(x[:, 4], reserve)
            reserved += len(idx)
            probe(ids[idx])
            focus -= reserve
            keep = mask[ids] < 0
            ids, cheap, x = ids[keep], cheap[keep], x[keep]
        neural = False
        if gate is not None:
            t = cpu()
            ginfo = [
                len(ids) / 1000,
                focus / len(ids),
                pct / 100,
                float(cheap.mean()),
                float(cheap.std()),
                mem.hits / max(1, mem.n + mem.missing),
            ]
            gain, ms = gate[0] @ ginfo + gate[1]
            neural = gain > RATE * max(0, ms)
            quote += 1
            gate_cpu += cpu() - t
        if neural:
            t = cpu()
            chosen = pick(rank.predict_proba(extra(ids, mask, cheap, x))[:, 1], focus)
            nn_cpu += cpu() - t
            calls += 1
        else:
            chosen = pick(cheap, focus)
        probe(ids[chosen])
        if explore:
            probe(ids[mask[ids] < 0][:explore])
        assert mem.n + mem.missing == cap
        if pct in (1, 5, 10, 25, 50, 75):
            result = rd.snapshot(pct, cap, mem.snapshot() + ref.snapshot())
    return dict(
        **result,
        nn_calls=calls,
        nn_ms=nn_cpu / 1e6,
        quotes=quote,
        gate_ms=gate_cpu / 1e6,
        reserve=reserved,
        screens=screen,
        policy_ms=policy_cpu / 1e6
    )


def fit_policy(d, data, details):
    Reader.training_reads = 0
    t = cpu()
    examples = []
    others = sorted(set(data) - {d})
    assert len(others) == 2 and d not in others and details["train"] == " ".join(others)
    for source in others:
        for seed in range(43600, 43612):
            dynamic_path(data[source], seed, examples=examples)
    X, y = zip(*examples)
    fit = make_pipeline(StandardScaler(), Ridge(alpha=30)).fit(X, y)
    a, b = fit.steps[0][1], fit.steps[1][1]
    w = b.coef_ / a.scale_
    policy = (w, b.intercept_ - w @ a.mean_)
    np.testing.assert_allclose(
        fit.predict(X), np.asarray(X) @ w.T + policy[1], atol=1e-11
    )
    details.update(
        policy_train_ms=(cpu() - t) / 1e6,
        policy_reads=Reader.training_reads,
        policy_examples=len(X),
        policy_bytes=len(pickle.dumps(policy)),
    )
    return policy


def parity(fixture, rank, gate):
    fixed = (np.zeros((5, 8)), np.array([0, 0, 1, 0, 0]))
    for mode, g in [("reserve", None), ("priced", gate)]:
        a = path(fixture, 83999, mode, rank, g)
        b = dynamic_path(fixture, 83999, rank, g, fixed)
        for field in (
            "observations",
            "reserve",
            "payload",
            "nn_calls",
            "quotes",
            "screens",
        ):
            assert a[field] == b[field], field


def run(out):
    out.mkdir(parents=True, exist_ok=True)
    data = {
        d: (pack(x), b, () if w is not None else None)
        for d, x, b, w in tables()
        if d != "seattle_proxy"
    }
    weather = next(w for d, x, b, w in tables() if d == "seattle_proxy")
    fits = []
    rows = []
    decisions = []
    with TemporaryDirectory(dir=out) as tmp:
        for d, fixture in data.items():
            rank, gate, details = train(d, data)
            policy = fit_policy(d, data, details)
            parity(fixture, rank, gate)
            fits.append(details)
            print("fitted", details, flush=True)
            for rep in range(12):
                seed = 84000 + rep
                for mode in np.random.default_rng(seed).permutation(MODES):
                    if d != "seattle_blind" and mode == "fixed75":
                        continue  # identical to stat
                    source = fixture if mode != "fixed75" else (*fixture[:2], weather)
                    if mode.startswith("dynamic"):
                        trace = []
                        r = dynamic_path(
                            source,
                            seed,
                            rank,
                            gate if mode == "dynamic_priced" else None,
                            policy,
                            trace=trace,
                        )
                        decisions.extend(
                            dict(domain=d, arm=mode, rep=rep, **z) for z in trace
                        )
                    else:
                        r = path(source, seed, mode, rank, gate)
                        r["policy_ms"] = 0.0
                    payload = r.pop("payload")
                    trials = [persist(Path(tmp) / "result", payload) for i in range(3)]
                    wc, ww, retained, disk = sorted(trials)[1]
                    # Evaluation joins full labels after terminal checkpoint.
                    values = np.frombuffer(fixture[0], "<f8")
                    goal = int(
                        np.isnan(values).sum()
                        if fixture[2] is None
                        else (values >= 25).sum()
                    )
                    count = Memory.restore(payload[:184])
                    estimate = Memory.restore(payload[-184:])
                    assert estimate.n > 0
                    assert r["observations"] == r["targets_read"] + (
                        3 * len(values) if mode == "fixed75" else 0
                    )
                    assert r["targets_read"] == (
                        len(values) if mode == "direct" else round(0.75 * len(values))
                    )
                    assert count.n + count.missing == r["targets_read"]
                    assert mode != "direct" or count.hits == goal
                    rows.append(
                        dict(
                            domain=d,
                            rep=rep,
                            arm=mode,
                            **r,
                            missing=count.missing,
                            miss_rate_error=abs(
                                estimate.missing / (estimate.n + estimate.missing)
                                - np.isnan(values).mean()
                            ),
                            hits=count.hits,
                            goal=goal,
                            recall=count.hits / goal,
                            mae_sd=abs(estimate.mean - np.nanmean(values))
                            / np.nanstd(values),
                            cpu_ms=(r["cpu_ns"] + wc) / 1e6,
                            wall_ms=(r["wall_ns"] + ww) / 1e6,
                            write_cpu_ns=wc,
                            write_wall_ns=ww,
                            retained=retained,
                            disk=disk
                        )
                    )
    df = pd.DataFrame(rows)
    assert len(df) == 228 and not df.duplicated(["domain", "rep", "arm"]).any()
    assert (df.obs_bytes == 8 * df.observations).all()
    assert df.query("arm=='dynamic'").nn_calls.max() == 0
    assert df.query("arm=='dynamic_priced'").quotes.min() == len(STEPS)
    assert len(decisions) == len(STEPS) * 12 * 3 * 2
    assert df.query("domain!='seattle_blind'").eval("missing==hits").all()
    assert (
        df.query("arm!='direct'")
        .groupby(["domain", "rep"])
        .miss_rate_error.nunique()
        .max()
        == 1
    )
    pd.DataFrame(decisions).to_csv(out / "table-decisions.csv", index=False)
    assert df.query("arm=='priced'").quotes.min() > 0
    assert df.query("arm in ['reserve','stat','fixed75','direct']").nn_calls.max() == 0
    prior = Path(__file__).parent / "acquisition/real.csv"
    if prior.exists():
        old = (
            pd.read_csv(prior)
            .query("method=='fixed75' and not domain.str.startswith('drift_')")
            .set_index(["domain", "rep"])
        )
        check = df.query("arm in ['stat','fixed75']").copy()
        check.loc[check.arm == "fixed75", "domain"] = "seattle_proxy"
        cols = ["hits", "observations", "goal", "targets_read"]
        assert (
            check.set_index(["domain", "rep"])[cols]
            .sort_index()
            .equals(old[cols].sort_index())
        )
    prior = Path(__file__).parent / "learned/table.csv"
    if prior.exists():
        keys = ["domain", "rep", "arm"]
        old = (
            pd.read_csv(prior)
            .query("arm in ['reserve','stat','fixed75','direct']")
            .set_index(keys)
        )
        cols = ["hits", "observations", "goal", "targets_read", "reserve"]
        assert df.set_index(keys).loc[old.index, cols].equals(old[cols])
    df.to_csv(out / "table.csv", index=False)
    pd.DataFrame(fits).to_csv(out / "table-fit.csv", index=False)
    s = df.drop(columns=["rep"]).groupby(["domain", "arm"]).mean()
    s.to_csv(out / "table-summary.csv")
    print(
        s[["recall", "nn_calls", "observations", "cpu_ms", "retained"]]
        .round(4)
        .to_string()
    )


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--out", type=Path, default=Path("dynamic"))
    run(p.parse_args().out)
