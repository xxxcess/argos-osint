"""Costed real-source prefix traces, offline only.

Source fixtures preload numeric columns as packed little-endian float64, with
NaN for missing. Observation bytes count decoded cells once, including reference
and auxiliary cells. They exclude metadata (positions, column names, block size),
the simulator's immutable fixture, CSV ingestion and filesystem page traffic.
Charged CPU and wall time cover the local reader, sampling, scoring, summaries
and snapshots. The caller separately charges stopping and checkpoint I/O.

weekly_co2, fertility and seattle_{proxy,blind} use protected random access.
The proxy reads all three auxiliary weather columns. Blind uses constants.
Quality on tables is absolute population-mean error in standard deviations.
drift_{nile,unemp,elec,nino} use chronological prefixes, with fully read
calibration and a quarter-rate monitor. Quality is signed drift F1 against
the entire scored horizon, including later events as missed. Only alarm count
(hits + errors) is public on drift traces. The twelve replays vary sampling,
not source populations. Different checkpoints reuse a nested observation path.
Payloads support final answers, not sampling resumption or raw reconstruction.
"""

from importlib.util import find_spec
from pathlib import Path
from struct import Struct
from time import perf_counter_ns, process_time_ns

import numpy as np
import pandas as pd

from resource_drift import series, sustained
from resource_policy import Memory
from resource_tables import BUDGETS, cues

CELL = Struct("<d")


class Reader:
    def __init__(self):
        self.count = 0
        self.wall = perf_counter_ns()
        self.cpu = process_time_ns()

    def get(self, column, index):
        self.count += 1
        return CELL.unpack_from(column, CELL.size * int(index))[0]

    def snapshot(self, pct, targets_read, payload):
        return dict(
            pct=pct,
            targets_read=targets_read,
            observations=self.count,
            obs_bytes=self.count * CELL.size,
            payload=payload,
            cpu_ns=process_time_ns() - self.cpu,
            wall_ns=perf_counter_ns() - self.wall,
        )


def pack(values):
    return np.asarray(values, dtype="<f8").tobytes()


def tables():
    sm = Path(find_spec("statsmodels").origin).parent / "datasets"
    vg = Path(find_spec("vega_datasets").origin).parent / "_data"
    yield "weekly_co2", pd.read_csv(sm / "co2/co2.csv").co2.to_numpy(), 52, None
    f = pd.read_csv(sm / "fertility/fertility.csv")
    yield "fertility", f[
        [str(y) for y in range(1960, 2012)]
    ].to_numpy().ravel(), 52, None
    w = pd.read_csv(vg / "seattle-weather.csv")
    weather = tuple(pack(w[k]) for k in ("wind", "temp_max", "temp_min"))
    yield "seattle_proxy", w.precipitation.to_numpy(), 30, weather
    yield "seattle_blind", w.precipitation.to_numpy(), 30, ()


def table_path(source, block, weather, seed):
    """Same nested sampling path as resource_tables.sample's protected arm."""
    reader = Reader()
    n = len(source) // CELL.size
    side = None
    if weather:
        wind, hi, lo = [
            pd.Series([reader.get(column, i) for i in range(n)]) for column in weather
        ]
        side = (
            wind.rank(pct=True).to_numpy(),
            (hi - lo).rank(pct=True, ascending=False).to_numpy(),
        )
    elif weather is not None:
        side = (np.full(n, 0.5),) * 2
    order = np.random.default_rng(seed).permutation(n)
    mask = np.full(n, -1, dtype=np.int8)
    memory, representative = Memory(), Memory()
    hold, visited = round(n * 0.1), 0
    rows = []

    def probe(ids, reserve=False):
        for i in ids:
            if mask[i] >= 0:
                raise ValueError("duplicate target")
            value = reader.get(source, i)
            event = np.isnan(value) if weather is None else value >= 25
            mask[i] = event
            memory.add(i, value, event)
            if reserve:
                representative.add(i, value, event)

    for pct in (1, 2, 3, 5, 7, 10, 15, 20, 25, 35, 50, 65, 75, 90, 100):
        cap = round(n * pct / 100)
        end = min(hold, round(0.4 * cap))
        probe(order[visited:end], True)
        visited = end
        ids = order[hold:]
        ids = ids[mask[ids] < 0]
        need = cap - memory.n - memory.missing
        explore = round(0.2 * need) if end == hold else 0
        if need > explore:
            score, _ = cues(ids, mask, block, side)
            probe(ids[np.argsort(-score, kind="stable")[: need - explore]])
        if explore:
            probe(ids[mask[ids] < 0][:explore])
        if pct in BUDGETS:
            assert memory.n + memory.missing == cap
            rows.append(
                reader.snapshot(pct, cap, memory.snapshot() + representative.snapshot())
            )
    return rows


def drift_path(source, season, width, rep):
    reader = Reader()
    prefix = (len(source) // CELL.size // (5 * season)) * season
    phase = [Memory() for _ in range(season)]
    for i in range(prefix):
        phase[i % season].add(i, reader.get(source, i))
    # Pooled residual variance without rereading the historical archive.
    sigma = (sum(m.m2 for m in phase) / prefix) ** 0.5
    if not sigma > 0:
        raise ValueError("constant calibration")
    levels = [m.mean for m in phase]
    reference = pack(levels + [sigma])
    size = ((len(source) // CELL.size - prefix) // width) * width
    rows = []
    z = Memory()
    alerts = bytearray()
    elapsed = 0
    # Before seeing any value, choose one position per four timestamps.
    rng = np.random.default_rng(84000 + rep)
    for pct in BUDGETS:
        horizon = round(size * pct / 100)
        for j in range(elapsed, horizon):
            if j % 4 == 0:
                slot = rng.integers(4)
            if j % 4 == slot:
                i = prefix + j
                z.add(i, (reader.get(source, i) - levels[i % season]) / sigma)
            if (j + 1) % width == 0:
                # 0 lower, 1 no alarm, 2 higher. Partial blocks never alert.
                alerts.append(1 + int(z.mean >= 1) - int(z.mean <= -1))
                z = Memory()
        elapsed = horizon
        rows.append(
            reader.snapshot(
                pct, reader.count - prefix, reference + z.snapshot() + bytes(alerts)
            )
        )
    return size, rows


def traces():
    for name, x, block, weather in tables():
        source = pack(x)
        for rep in range(12):
            rows = table_path(source, block, weather, 84000 + rep)
            # Labels are joined by the evaluator after the trajectory is frozen.
            goal = int(np.isnan(x).sum() if weather is None else (x >= 25).sum())
            mu, sd = np.nanmean(x), np.nanstd(x)
            for r in rows:
                payload = r["payload"]
                m, ref = [
                    Memory.restore(part)
                    for part in (
                        payload[: len(payload) // 2],
                        payload[len(payload) // 2 :],
                    )
                ]
                est = m if r["pct"] == 100 else ref
                assert est.n > 0
                if r["pct"] == 100:
                    assert m.hits == goal and np.isclose(est.mean, mu)
                yield dict(
                    domain=name,
                    rep=rep,
                    capacity=len(x),
                    hits=m.hits,
                    goal=goal,
                    errors=0,
                    quality=float(abs(est.mean - mu) / sd),
                    **r
                )

    for name, (_, x, season, width) in zip(
        ("drift_nile", "drift_unemp", "drift_elec", "drift_nino"), series(), strict=True
    ):
        source = pack(x)
        for rep in range(12):
            size, rows = drift_path(source, season, width, rep)
            prefix = len(x) // (5 * season) * season
            ref = np.frombuffer(rows[-1]["payload"], dtype="<f8", count=season + 1)
            labels = [
                sustained(
                    [(x[i] - ref[i % season]) / ref[-1] for i in range(t, t + width)]
                )
                for t in range(prefix, prefix + size, width)
            ]
            goal = sum(v != 0 for v in labels)
            for r in rows:
                alarms = r["payload"][
                    (season + 1) * CELL.size + len(Memory().snapshot()) :
                ]
                hits = sum(int(v != 0 and v == a - 1) for a, v in zip(alarms, labels))
                issued = sum(a != 1 for a in alarms)
                yield dict(
                    domain=name,
                    rep=rep,
                    capacity=size,
                    hits=hits,
                    goal=goal,
                    errors=issued - hits,
                    quality=2 * hits / max(1, goal + issued),
                    **r
                )
