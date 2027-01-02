"""Training-only local votes for the secondary review experiment."""

import numpy as np


class Readout:
    """Same train-only local usefulness readout for all projections."""

    def __init__(self, method, seed, X, y):
        from sklearn.neighbors import NearestNeighbors
        from sklearn.preprocessing import StandardScaler

        from projection import View

        self.raw = method == "raw"
        if self.raw:
            self.view = StandardScaler().fit(X)
            coords = self.view.transform(X)
            group = np.full(len(X), -1)
            self.info = {}
        else:
            self.view = View(method, seed).fit(X)
            coords = self.view.coords
            group = self.view.groups
            self.info = self.view.info
        self.y = y
        self.neighbors = NearestNeighbors(
            n_neighbors=min(11, len(X)), n_jobs=1, algorithm="kd_tree"
        ).fit(coords)
        self.rate = {
            int(g): float((1 + y[group == g].sum()) / (2 + (group == g).sum()))
            for g in np.unique(group)
            if g >= 0
        }

    def score(self, x):
        if self.raw:
            coords = self.view.transform(x)
            groups = np.full(len(x), -1)
        else:
            coords, groups = self.view.transform(x)
        d, n = self.neighbors.kneighbors(coords)
        w = 1 / (1.0e-6 + d)
        local = np.sum(self.y[n] * w, axis=1) / w.sum(axis=1)
        rate = np.array([self.rate.get(int(g), v) for g, v in zip(groups, local)])
        return np.clip(0.7 * local + 0.3 * rate, 0, 1), coords
