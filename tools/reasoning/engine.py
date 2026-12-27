"""Offline bounded graph reasoning over an already-authorized shortlist.

An edge (i,j) lets i read j. Nodes after 'count' supply evidence only.
No labels, side effects, persistent memory, or authority to admit new actions.
"""

import atexit
import math
import subprocess
import threading
from dataclasses import dataclass
from pathlib import Path

ARMS = ("current", "repeat", "native", "written", "hybrid")
NATIVE = Path(__file__).resolve().parents[2] / "target/agents/reasoning-max"
_lock = threading.Lock()
_worker = None


@dataclass(frozen=True)
class Decision:
    selected: int
    values: tuple[float, ...]
    rounds: int
    trace: tuple[tuple[float, ...], ...]


@atexit.register
def close():
    global _worker
    if _worker is not None:
        _worker.stdin.close()
        _worker.wait()
        _worker.stdout.close()
        _worker = None


def _native(values, edges, depth):
    global _worker
    with _lock:
        if _worker is None:
            _worker = subprocess.Popen(
                [str(NATIVE)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
            )
        print(
            len(values),
            depth,
            *values,
            *(i for edge in edges for i in edge),
            file=_worker.stdin,
            flush=True,
        )
        row = _worker.stdout.readline().split()
    if len(row) != len(values) + 1:
        raise RuntimeError("invalid native solver response")
    return tuple(map(float, row[1:])), int(row[0])


def _scale(values):
    lo, hi = min(values), max(values)
    span = hi - lo
    if not math.isfinite(span):
        raise ValueError("range too large")
    return tuple((v - lo) / (span or 1) for v in values)


# Each token is [constant, original, state]. A single scalar head followed by a
# fixed linear readout of [original, attended]. Sparse mask includes self.
Q, K, V = (1.0, 0.0, 0.0), (0.0, 0.0, 1.0), (0.0, 0.0, 1.0)
OUT = (0.65, 0.35)


def _block(initial, state, neighbors, hard):
    tokens = [(1.0, x, y) for x, y in zip(initial, state)]
    q, k, v = ([sum(a * b for a, b in zip(t, w)) for t in tokens] for w in (Q, K, V))
    updated = []
    for i, indices in enumerate(neighbors):
        if hard:
            winner = max(indices, key=lambda j: q[i] * k[j])
            read = v[winner]
        else:
            weights = [math.exp(q[i] * k[j]) for j in indices]
            read = sum(w * v[j] for w, j in zip(weights, indices)) / sum(weights)
        updated.append(OUT[0] * initial[i] + OUT[1] * read)
    return tuple(updated)


def reason(arm, scores, facts, edges, depth=3, *, count=None, trace=False):
    scores, facts = tuple(map(float, scores)), tuple(map(float, facts))
    n = len(scores)
    count = n if count is None else count
    if (
        arm not in ARMS
        or not 1 <= n <= 4096
        or len(facts) != n
        or type(depth) is not int
        or not 1 <= depth <= 64
        or type(count) is not int
        or not 1 <= count <= n
        or not all(map(math.isfinite, scores + facts))
    ):
        raise ValueError("invalid policy inputs or budget")
    links = set()
    for i, j in edges:
        if not (0 <= i < n and 0 <= j < n and int(i) == i and int(j) == j):
            raise ValueError("invalid evidence edge")
        links.add((int(i), int(j)))
        if len(links) > 65536:
            raise ValueError("too many edges")
    links = sorted(links)
    steps, history = 0, []
    if arm == "current":
        result = scores
    elif arm == "native":
        result, steps = _native(_scale(facts), links, depth)
    else:
        neighbors = [[i] for i in range(n)]
        for i, j in links:
            if i != j:
                neighbors[i].append(j)
        initial = state = _scale(scores if arm == "repeat" else facts)
        for steps in range(1, depth + 1):
            updated = _block(initial, state, neighbors, arm != "repeat")
            if trace:
                history.append(updated)
            if updated == state:
                break
            state = updated
        result = state
        if arm == "hybrid":
            result = tuple(0.55 * x + 0.45 * y for x, y in zip(_scale(scores), state))
    return Decision(
        max(range(count), key=result.__getitem__), result, steps, tuple(history)
    )


def choose(arm, scores, facts, edges, depth=3, *, count=None):
    return reason(arm, scores, facts, edges, depth, count=count).selected
