"""Synthetic held-out anomaly ranking. This is an auxiliary projection diagnostic."""

import time

import numpy as np
from sklearn.preprocessing import StandardScaler

from projection import METHODS, View


def delivery(seed):
    """Reproduce the six-feature, 4,800-row delivery example in draw order."""
    rng = np.random.default_rng(seed)
    n = 4800
    t = rng.beta(2.7, 2.8, n)
    cargo = rng.beta(2.7, 2.8, n)
    plan = np.rint(30 + t * 200)
    late = rng.random(n) < 0.08
    actual = np.rint(plan + rng.normal(0, 4, n) + late * 45)
    distance = np.rint(6 + t * 115 + rng.normal(0, 6, n))
    packages = np.rint(6 + cargo * 120 + rng.normal(0, 3, n))
    weight = np.rint(20 + cargo * 220 + rng.normal(0, 13, n))
    volume = np.round(2 + cargo * 17 + rng.normal(0, 1, n), 2)
    return np.column_stack((plan, actual, distance, packages, weight, volume)), late


def sensor(seed):
    """A single shifted reading surrounded by independent Gaussian channels."""
    rng = np.random.default_rng(seed + 10_000)
    x = rng.normal(size=(1200, 8))
    shifted = rng.random(len(x)) < 0.08
    x[shifted, 0] += 4.5
    return x, shifted


def fit_view(name, seed, train, test):
    start = time.perf_counter()
    if name == "raw":
        scale = StandardScaler().fit(train)
        a, b = scale.transform(train), scale.transform(test)
        info = {"features": a.shape[1]}
    else:
        model = View(name, seed).fit(train)
        a, (b, _) = model.coords, model.transform(test)
        info = model.info
    center = np.median(a, axis=0)
    mad = 1.4826 * np.median(np.abs(a - center), axis=0)
    scale = np.where(mad > 1.0e-9, mad, np.maximum(a.std(axis=0), 1.0e-9))
    train_score = np.max(np.abs(a - center) / scale, axis=1)
    scores = np.max(np.abs(b - center) / scale, axis=1)
    tail = np.quantile(train_score, 0.95) / max(np.median(train_score), 1.0e-9)
    if not (np.isfinite(scores).all() and np.isfinite(tail)):
        raise ValueError("Nonfinite row score")
    return {
        "scores": scores,
        "coords": b,
        "info": info,
        "tail": float(tail),
        "ms": (time.perf_counter() - start) * 1000,
    }


def predict(seed, train, test):
    """Route using training scores alone. No event labels enter this function."""
    views = {"raw": fit_view("raw", seed, train, test)}
    start = time.perf_counter()
    for method in METHODS:
        views[method] = fit_view(method, seed, train, test)
    route = max(METHODS, key=lambda m: views[m]["tail"])
    views["adaptive"] = dict(
        views[route], route=route, ms=(time.perf_counter() - start) * 1000
    )
    for view in views.values():
        flags = np.zeros(len(test), dtype=bool)
        flags[np.argsort(-view["scores"], kind="stable")[: len(test) // 10]] = True
        view["flags"] = flags
    return views
