"""Selective graph-theoretic scatterplot diagnostics for the projection benchmark.

Based on Wilkinson & Wills (2008), Scagnostics Distributions, appendix A,
https://doi.org/10.1198/106186008X320465. This is a six-measure adaptation.
See scagnostics.md for the pair screening, binning, and ranking choices.
"""

from __future__ import annotations

import operator
from functools import lru_cache

import numpy as np
from scipy.sparse import csr_matrix
from scipy.sparse.csgraph import minimum_spanning_tree
from scipy.spatial.distance import pdist
from scipy.stats import rankdata

_GRID = 12
_MAX_COLUMNS = 128


def _center_unit(a):
    centered = a - a.mean(axis=0)
    lengths = np.sqrt((centered * centered).sum(axis=0))
    return centered / np.where(lengths > 0, lengths, 1)


def _screen(ranks, budget, rng):
    """Spend 3/4 of an oversubscribed budget on rank associations."""
    i, j = np.triu_indices(ranks.shape[1], 1)
    if len(i) <= budget:
        return i, j
    # Include U shapes and rings where Spearman can be close to zero.
    curved = _center_unit(ranks * ranks)
    cross = ranks.T @ curved
    screen = np.maximum.reduce(
        [
            np.abs((ranks.T @ ranks)[i, j]),
            np.abs(cross[i, j]),
            np.abs(cross[j, i]),
            np.abs((curved.T @ curved)[i, j]),
        ]
    )
    order = np.argsort(-screen, kind="stable")
    take = budget - budget // 4
    extra = rng.choice(order[take:], budget - take, replace=False)
    chosen = np.concatenate((order[:take], extra))
    return i[chosen], j[chosen]


@lru_cache(maxsize=32)
def _triangle(n):
    # pdist emits upper-triangle entries in CSR row order.
    indices = np.triu_indices(n, 1)[1].astype(np.int32)
    starts = np.arange(n + 1, dtype=np.int32)
    return indices, starts * (2 * n - starts - 1) // 2


def _mst(xy):
    n = len(xy)
    indices, indptr = _triangle(n)
    graph = csr_matrix((pdist(xy), indices.copy(), indptr.copy()), shape=(n, n))
    tree = minimum_spanning_tree(graph, overwrite=True)
    return np.repeat(np.arange(n), np.diff(tree.indptr)), tree.indices, tree.data


def _clumpy(a, b, length, n):
    """Single-linkage RUNT contrast, ignoring tiny branches (Eq. A.7)."""
    parent = list(range(n))
    size = [1] * n
    height = [0.0] * n
    min_size = max(3, (n + 19) // 20)
    best = 0.0

    def root(v):
        while parent[v] != v:
            v = parent[v]
        return v

    edges = zip(length.tolist(), a.tolist(), b.tolist())
    for gap, u, v in sorted(edges):
        big, small = root(u), root(v)
        if size[big] < size[small]:
            big, small = small, big
        if size[small] >= min_size:
            h = height[small]
            if size[big] == size[small]:
                h = max(h, height[big])
            best = max(best, 1.0 - h / gap)
        parent[small] = big
        size[big] += size[small]
        height[big] = gap
    return best


def _profile(xy, rho2):
    profile = {
        "monotonic": float(min(1, rho2)),
        "clumpy": 0.0,
        "stringy": 0.0,
        "striated": 0.0,
        "outlying": 0.0,
        "skewed": 0.0,
    }
    if len(xy) < 4:
        return profile
    a, b, length = _mst(xy)
    q1, q3 = np.quantile(length, [0.25, 0.75])
    short = length <= q3 + 1.5 * (q3 - q1) + 1e-12
    # Any incident short edge excludes a vertex from the outlier set.
    out = np.ones(len(xy), dtype=bool)
    out[a[short]] = False
    out[b[short]] = False
    if out.any():
        drop = out[a] | out[b]
        profile["outlying"] = float(length[drop].sum() / length.sum())
        xy = xy[~out]
        if len(xy) < 4:
            return profile
        if drop.sum() == out.sum():
            # Pruning leaves preserves the minimality of the remaining tree.
            remap = np.cumsum(~out) - 1
            a, b, length = remap[a[~drop]], remap[b[~drop]], length[~drop]
        else:
            a, b, length = _mst(xy)
    n = len(xy)
    q10, q50, q90 = np.quantile(length, [0.1, 0.5, 0.9])
    if q90 - q10 > 1e-12:
        profile["skewed"] = float((q90 - q50) / (q90 - q10))
    degree = np.bincount(a, minlength=n) + np.bincount(b, minlength=n)
    two = degree == 2
    interior = np.count_nonzero(degree > 1)
    if interior:
        profile["stringy"] = float((np.count_nonzero(two) / interior) ** 3)
    # For unit vectors u and v, |u+v|^2 = 2 + 2 cos(theta).
    unit = (xy[b] - xy[a]) / length[:, None]
    vectors = np.zeros_like(xy)
    np.add.at(vectors, a, unit)
    np.subtract.at(vectors, b, unit)
    straight = (vectors * vectors).sum(axis=1) < 0.5
    profile["striated"] = float(np.count_nonzero(two & straight) / n)
    profile["clumpy"] = _clumpy(a, b, length, n)
    return profile


def select_pairs(
    x, seed=42, max_pairs=64
) -> list[tuple[int, int, float, dict[str, float]]]:
    """Rank feature pairs on finite numeric training rows, without labels.

    Return (column i, column j, heuristic score, six diagnostics), best first.
    Empty when fewer than three rows or two varying columns are available.
    Scores determine exploration order only. Validate on separate rows.
    """
    x = np.asarray(x, dtype=np.float64)
    budget = operator.index(max_pairs)
    if x.ndim != 2 or not np.isfinite(x).all():
        raise ValueError("x must be a finite numeric matrix")
    if budget < 0:
        raise ValueError("max_pairs must be nonnegative")
    if budget == 0 or x.shape[0] < 3:
        return []
    rng = np.random.default_rng(seed)
    cols = np.flatnonzero(np.ptp(x, axis=0) > 0)
    if len(cols) < 2:
        return []
    if len(cols) > _MAX_COLUMNS:
        cols = np.sort(rng.choice(cols, _MAX_COLUMNS, replace=False))
    x = x[:, cols]
    ranks = _center_unit(rankdata(x, axis=0, method="average"))
    left, right = _screen(ranks, budget, rng)
    z = (x - x.min(axis=0)) / np.ptp(x, axis=0)
    cells = np.minimum((_GRID * z).astype(np.int64), _GRID - 1)
    ranked = []
    for i, j in zip(left, right):
        index = cells[:, i] * _GRID + cells[:, j]
        counts = np.bincount(index)
        active = counts > 0
        sums = np.column_stack(
            (np.bincount(index, z[:, i]), np.bincount(index, z[:, j]))
        )
        xy = sums[active] / counts[active, None]
        d = _profile(xy, (ranks[:, i] @ ranks[:, j]) ** 2)
        # One strong kind of structure suffices to warrant investigation.
        score = max(
            d["monotonic"],
            0.90 * d["clumpy"],
            0.85 * d["outlying"],
            (d["stringy"] + d["striated"]) / 2,
        )
        ranked.append((int(cols[i]), int(cols[j]), float(score), d))
    return sorted(ranked, key=lambda row: (-row[2], row[0], row[1]))
