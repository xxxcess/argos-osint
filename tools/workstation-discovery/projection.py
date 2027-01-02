"""Bounded discovery transforms for numeric tables. Fit without targets on training rows only."""

import numpy as np
from sklearn.cluster import KMeans
from sklearn.decomposition import PCA
from sklearn.preprocessing import StandardScaler

from scagnostics import select_pairs

METHODS = ("pca", "umap", "pursuit", "scag")


def pursue(z, seed, width=3):
    """Sparse projection pursuit. Rank unit vectors by clipped excess kurtosis.
    Mix both signs of pairwise contrasts with random sparse combinations.
    Penalize redundancy by correlation in observed coordinates.
    """
    rng = np.random.default_rng(seed)
    n, p = z.shape
    if n > 2048:
        z = z[rng.choice(n, 2048, replace=False)]
    d = np.eye(p)
    i, j = np.triu_indices(p, 1)
    if len(i) > 192:
        take = rng.choice(len(i), 192, replace=False)
        i, j = i[take], j[take]
    sparse = np.zeros((96, p))
    for row in sparse:
        support = rng.choice(p, min(p, 4), replace=False)
        row[support] = rng.normal(size=len(support))
    d = np.vstack([d, d[i] - d[j], d[i] + d[j], sparse])
    d /= np.maximum(1.0e-12, np.linalg.norm(d, axis=1, keepdims=True))
    v = z @ d.T
    v -= v.mean(axis=0)
    sd = v.std(axis=0)
    v /= np.maximum(1.0e-9, sd)
    score = np.abs((v.clip(-5, 5) ** 4).mean(axis=0) - 3)
    score[sd < 1.0e-6] = -np.inf
    ranks = np.argsort(-score, kind="stable")
    keep = []
    for k in ranks:
        if not np.isfinite(score[k]):
            break
        if keep and np.max(np.abs(v[:, keep].T @ v[:, k]) / len(v)) > 0.85:
            continue
        keep.append(int(k))
        if len(keep) == width:
            break
    if not keep:
        raise ValueError("No varying direction")
    return d[keep].T, [float(score[k]) for k in keep], len(d)


class View:
    """One fitted representation and clustering with deterministic out-of-sample assignment."""

    def __init__(self, method, seed=42):
        if method not in METHODS:
            raise ValueError(method)
        self.method, self.seed = method, int(seed)

    def fit(self, X):
        X = np.asarray(X, float)
        if (
            X.ndim != 2
            or len(X) < 8
            or not np.isfinite(X).all()
            or not np.ptp(X, axis=0).any()
        ):
            raise ValueError("Need at least eight finite rows with variation")
        self.scale = StandardScaler().fit(X)
        z = self.scale.transform(X)
        self.info = {}
        m = self.method
        k = min(3, X.shape[1])
        if m == "pca":
            self.mapper = PCA(n_components=k, svd_solver="full").fit(z)
            c = self.mapper.transform(z)
            self.info["explained"] = self.mapper.explained_variance_ratio_.tolist()
        elif m == "umap":
            from umap import UMAP

            self.mapper = UMAP(
                n_neighbors=min(15, len(z) - 1),
                min_dist=0.1,
                n_components=3,
                n_epochs=100,
                init="random",
                random_state=self.seed,
                transform_seed=self.seed,
                n_jobs=1,
            )
            c = self.mapper.fit_transform(z)
        elif m == "pursuit":
            self.directions, self.info["excess"], self.info["searched"] = pursue(
                z, self.seed
            )
            c = z @ self.directions
            self.info["directions"] = self.directions.T.tolist()
        else:
            pairs = select_pairs(z, self.seed, max_pairs=64)
            self.info["pair_count"] = len(pairs)
            self.info["top_pairs"] = pairs[:6]
            self.indices = []
            for i, j, score, diagnostics in pairs:
                for field in (i, j):
                    if field in self.indices:
                        continue
                    if (
                        self.indices
                        and np.max(np.abs(z[:, self.indices].T @ z[:, field]) / len(z))
                        > 0.96
                    ):
                        continue
                    self.indices.append(field)
                    if len(self.indices) >= k:
                        break
                if len(self.indices) >= k:
                    break
            if not self.indices:
                self.indices = [int(np.argmax(z.var(0)))]
            self.info["fields"] = self.indices
            c = z[:, self.indices]
        self.coords = np.ascontiguousarray(c, dtype=float)
        if m == "umap":
            from hdbscan import HDBSCAN

            self.cluster = HDBSCAN(
                min_cluster_size=max(4, min(24, len(z) // 30)),
                min_samples=4,
                core_dist_n_jobs=1,
                prediction_data=True,
            )
        else:
            count = min(24, max(2, int(np.sqrt(len(z) / 2))), len(np.unique(c, axis=0)))
            self.cluster = KMeans(n_clusters=count, n_init=5, random_state=self.seed)
        self.groups = self.cluster.fit_predict(self.coords)
        self.info["clusters"] = len(set(self.groups) - {-1})
        self.info["noise"] = int((self.groups < 0).sum())
        return self

    def transform(self, X):
        z = self.scale.transform(X)
        if self.method in ("pca", "umap"):
            c = self.mapper.transform(z)
        elif self.method == "pursuit":
            c = z @ self.directions
        else:
            c = z[:, self.indices]
        c = np.ascontiguousarray(c, dtype=float)
        if self.method == "umap":
            from hdbscan import approximate_predict

            g = approximate_predict(self.cluster, c)[0]
        else:
            g = self.cluster.predict(c)
        return c, g
