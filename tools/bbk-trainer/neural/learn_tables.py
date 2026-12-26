"""Real table pricing. Inputs are preloaded packed float64 columns."""

from pathlib import Path
from tempfile import TemporaryDirectory
from time import process_time_ns as cpu, perf_counter_ns as wall
import argparse, pickle
import pandas as pd
import numpy as np
from sklearn.neural_network import MLPClassifier
from sklearn.linear_model import Ridge
from sklearn.pipeline import make_pipeline
from sklearn.preprocessing import StandardScaler
from price_real import Reader as BaseReader, pack, tables
from price_run import persist
from resource_policy import Memory
from resource_tables import cues

STEPS = (1, 2, 3, 5, 7, 10, 15, 20, 25, 35, 50, 65, 75)
MODES = ("fixed75", "stat", "reserve", "neural", "priced", "direct")
RATE = 0.1  # required expected extra discoveries per millisecond of added CPU


class Reader(BaseReader):
    training_reads = 0

    def get(self, column, index):
        Reader.training_reads += 1
        return super().get(column, index)


def extra(ids, mask, cheap, x):
    # Include the nearest two physical neighbors even across a time boundary.
    i = (ids[:, None] + np.array([-2, -1, 1, 2])).clip(0, len(mask) - 1)
    return np.column_stack(
        [x, cheap, (mask[i] == 1).sum(1) / 4, (mask[i] >= 0).sum(1) / 4]
    )


def hidden(reader, source, idx, rain):
    v = reader.get(source, idx)
    return v, bool(v >= 25 if rain else np.isnan(v))


def side_info(reader, n, weather):
    if weather is None:
        return None
    if not weather:
        return (np.full(n, 0.5),) * 2
    w, hi, lo = [
        pd.Series([reader.get(column, i) for i in range(n)]) for column in weather
    ]
    return (
        w.rank(pct=True).to_numpy(),
        (hi - lo).rank(pct=True, ascending=False).to_numpy(),
    )


def pick(score, k):
    return np.argsort(-score, kind="stable")[:k]


def fit_rank(data, seed):
    xs = []
    ys = []
    for src, block, weather in data:
        n = len(src) // 8
        reader = Reader()
        side = side_info(reader, n, weather)
        y = np.array([hidden(reader, src, i, weather is not None)[1] for i in range(n)])
        rng = np.random.default_rng(seed)
        for pct in (5, 25, 50, 65):
            mask = np.full(n, -1, np.int8)
            sample = rng.permutation(n)
            known = sample[: round(n * pct / 100)]
            mask[known] = y[known]
            ids = sample[len(known) :][:2000]
            xs.append(extra(ids, mask, *cues(ids, mask, block, side)))
            ys.append(y[ids])
    # Fully supervised fit on training sources only.
    return MLPClassifier(
        hidden_layer_sizes=(12,),
        solver="lbfgs",
        max_iter=1000,
        tol=0.0003,
        alpha=0.5,
        random_state=seed,
    ).fit(np.vstack(xs), np.concatenate(ys))


def path(data, seed, mode, rank=None, gate=None, examples=None):
    src, block, weather = data
    rd = Reader()
    n = len(src) // 8
    mask = np.full(n, -1, np.int8)
    mem = Memory()
    ref = Memory()
    calls = screen = reserved = quote = nn_cpu = gate_cpu = 0

    def probe(ids, base=False):
        for i in ids:
            assert mask[i] < 0
            v, hit = hidden(rd, src, i, weather is not None)
            mask[i] = hit
            mem.add(i, v, hit)
            if base:
                ref.add(i, v, hit)

    if mode == "direct":
        probe(range(n))
        result = rd.snapshot(100, n, mem.snapshot())
    else:
        side = side_info(rd, n, weather if mode == "fixed75" or weather is None else ())
        order = np.random.default_rng(seed).permutation(n)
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
            if focus:
                cheap, x = cues(ids, mask, block, side)
                screen += len(ids)
                # Reserve 20% of focused work for lightly visited blocks.
                # Stable priority ties inherit the shuffled ordering.
                reserve = (
                    round(focus * 0.2) if mode in ("reserve", "neural", "priced") else 0
                )
                if reserve:
                    idx = pick(x[:, 4], reserve)
                    reserved += len(idx)
                    probe(ids[idx])
                    focus -= reserve
                    keep = mask[ids] < 0
                    ids = ids[keep]
                    cheap = cheap[keep]
                    x = x[keep]
                neural = mode == "neural"
                if mode == "priced" or examples is not None:
                    t = cpu()
                    info = [
                        len(ids) / 1000,
                        focus / len(ids),
                        pct / 100,
                        float(cheap.mean()),
                        float(cheap.std()),
                        mem.hits / max(1, mem.n + mem.missing),
                    ]
                    if mode == "priced":
                        gain, ms = gate[0] @ info + gate[1]
                        neural = gain > RATE * max(0, ms)
                        quote += 1
                    gate_cpu += cpu() - t
                if neural or examples is not None:
                    t = cpu()
                    scores = rank.predict_proba(extra(ids, mask, cheap, x))[:, 1]
                    nn = pick(scores, focus)
                    ns = cpu() - t
                    calls += 1
                    nn_cpu += ns
                if not neural:
                    t = cpu()
                    stat = pick(cheap, focus)
                    base_ns = cpu() - t
                    if examples is not None:
                        # Offline scorer only. Model inputs and paths exclude
                        # both counterfactual labels and values.
                        assert mode == "reserve"
                        evaluator = Reader()

                        def hits(idx):
                            return sum(
                                hidden(evaluator, src, i, weather is not None)[1]
                                for i in ids[idx]
                            )

                        examples.append(
                            (info, [hits(nn) - hits(stat), (ns - base_ns) / 1e6])
                        )
                probe(ids[nn if neural else stat])
            if explore:
                probe(ids[mask[ids] < 0][:explore])
            if pct in (1, 5, 10, 25, 50, 75):
                result = rd.snapshot(pct, cap, mem.snapshot() + ref.snapshot())
    return dict(
        **result,
        nn_calls=calls,
        nn_ms=nn_cpu / 1e6,
        quotes=quote,
        gate_ms=gate_cpu / 1e6,
        reserve=reserved,
        screens=screen
    )


def train(target, data):
    Reader.training_reads = 0
    start = cpu()
    others = sorted(set(data) - {target})
    assert len(others) == 2
    examples = []
    for test, fit in [others, others[::-1]]:
        assert target not in (test, fit) and test != fit
        rank = fit_rank([data[fit]], 324)
        for seed in range(23100, 23106):
            path(data[test], seed, "reserve", rank, examples=examples)
    X, y = zip(*examples)
    gate = make_pipeline(StandardScaler(), Ridge(alpha=5)).fit(X, y)
    scaler, reg = gate.steps[0][1], gate.steps[1][1]
    weights = reg.coef_ / scaler.scale_
    bias = reg.intercept_ - weights @ scaler.mean_
    np.testing.assert_allclose(
        gate.predict(X), np.asarray(X) @ weights.T + bias, atol=1e-11
    )
    gate = (weights, bias)
    rank = fit_rank([data[k] for k in others], 324)
    return (
        rank,
        gate,
        dict(
            domain=target,
            train=" ".join(others),
            examples=len(y),
            training_reads=Reader.training_reads,
            train_ms=(cpu() - start) / 1e6,
            model_bytes=len(pickle.dumps((rank, gate))),
            gain=np.mean(y, 0)[0],
            extra_ms=np.mean(y, 0)[1],
        ),
    )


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
    with TemporaryDirectory(dir=out) as tmp:
        for d, fixture in data.items():
            rank, gate, details = train(d, data)
            fits.append(details)
            print("fitted", details, flush=True)
            for rep in range(12):
                seed = 84000 + rep
                for mode in np.random.default_rng(seed).permutation(MODES):
                    if d != "seattle_blind" and mode == "fixed75":
                        continue  # identical to stat
                    source = fixture if mode != "fixed75" else (*fixture[:2], weather)
                    r = path(source, seed, mode, rank, gate)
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
    assert len(df) == 192 and not df.duplicated(["domain", "rep", "arm"]).any()
    assert (df.obs_bytes == 8 * df.observations).all()
    assert df.query("arm=='neural'").nn_calls.min() > 0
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
    p.add_argument("--out", type=Path, default=Path("learned"))
    run(p.parse_args().out)
