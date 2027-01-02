"""Fit a rare shifted component and compare against a smooth skewed background."""

import numpy as np
from scipy.special import expit, stdtrit
from scipy.stats import binom, yeojohnson


def _fit(values):
    """Bounded EM for two normal populations with shared variance and ordered means."""
    background, shifted, variance, weight = (
        0.0,
        float(np.quantile(values, 0.97)),
        1.0,
        0.10,
    )
    for _ in range(32):
        previous_weight = weight
        if variance < 1e-10 or shifted <= background or not 0 < weight < 1:
            return None
        odds = np.log(weight / (1 - weight))
        w = expit(
            odds
            + (shifted - background)
            * (values - 0.5 * (background + shifted))
            / variance
        )
        weight = float(w.mean())
        if weight < 0.005 or weight > 0.30:
            return None
        background = float(np.average(values, weights=1 - w))
        shifted = float(np.average(values, weights=w))
        variance = float(
            np.mean((1 - w) * (values - background) ** 2 + w * (values - shifted) ** 2)
        )
        if abs(weight - previous_weight) < 1e-7:
            break
    if variance < 1e-10 or shifted <= background:
        return None
    return background, shifted, variance, weight


def _background(fit, calibration):
    """Fit a single Gaussian after a Yeo-Johnson transform. Include the Jacobian."""

    def jacobian(x):
        return np.sign(x) * np.log1p(np.abs(x))

    train_jac = jacobian(fit).mean()
    best = -np.inf
    params = (1.0, 0.0, 1.0)
    for power in (1.0, 0.75, 0.5, 0.25, 0.0):
        y = yeojohnson(fit, lmbda=power)
        sigma = max(float(y.std()), 1e-8)
        ll = (power - 1) * train_jac - np.log(sigma)
        if ll > best:
            best = ll
            params = power, float(y.mean()), sigma
    power, mu, sigma = params
    resid = (yeojohnson(calibration, lmbda=power) - mu) / sigma
    return power, (power - 1) * jacobian(calibration) - np.log(sigma) - 0.5 * resid**2


def _gain(fit, cal, model):
    lo, hi, var, w = model
    sd = float(np.sqrt(var))
    power, null = _background(fit, cal)
    # The candidate is already centered at its training median. A heavy-tailed
    # symmetric distribution can produce isolated extreme readings on either side.
    scale = max(float(np.median(np.abs(fit)) / stdtrit(4, 0.75)), 1.0e-8)
    heavy = np.log(0.375 * np.sqrt(2 * np.pi) / scale) - 2.5 * np.log1p(
        0.25 * (cal / scale) ** 2
    )
    mixture = np.logaddexp(
        np.log1p(-w) - 0.5 * (cal - lo) ** 2 / var,
        np.log(w) - 0.5 * (cal - hi) ** 2 / var,
    ) - np.log(sd)
    gain = float(mixture.sum() - max(null.sum(), heavy.sum()))
    return power, gain


def nominate(candidates, n):
    """Rank on the fitting rows alone so a long-tailed field cannot monopolize review."""
    # Only eligible directions enter. Calibrate one winner, with no retries.
    best = None
    high = -np.inf
    for candidate in candidates:
        fit = candidate[1][:n]
        model = _fit(fit)
        if model is None:
            continue
        lo, hi, var, w = model
        if not 0.01 <= w <= 0.20 or hi - lo < 3 * np.sqrt(var):
            continue
        _, gain = _gain(fit, fit, model)
        if np.isfinite(gain) and gain > high:
            high = gain
            best = (candidate, model, gain)
    return best


def validate_shift(nomination, n, n_train):
    """Calibration may reject a nomination. Scored rows cannot set the cutoff."""
    (info, signed, _), model, fit_gain = nomination
    fit, cal = signed[:n], signed[n:n_train]
    facts = {"candidate": info, "fitting_gain": fit_gain}
    lo, hi, var, w = model
    sd = float(np.sqrt(var))
    separation = (hi - lo) / sd
    # Posterior midpoint under equal error costs with a floor in background standard deviations.
    threshold = max(
        lo + 3.0 * sd, 0.5 * (lo + hi) + var * np.log((1 - w) / w) / (hi - lo)
    )
    hits = int((cal > threshold).sum())
    facts.update(
        background=lo,
        shifted=hi,
        sigma=sd,
        weight=w,
        separation=separation,
        threshold=float(threshold),
        hits=hits,
    )
    if fit_gain < np.log(n):
        return False, dict(
            **facts,
            reason="The fitting data favored a single background or showed too little improvement.",
        )
    if not max(5, 0.01 * len(cal)) <= hits <= 0.2 * len(cal):
        return False, dict(
            **facts, reason="Too few or too many calibration readings cross the cutoff."
        )
    opposite = int((cal < 2 * lo - threshold).sum())
    probability = float(binom.sf(hits - 1, hits + opposite, 0.5))
    facts.update(opposite=opposite, sign_tail_probability=probability)
    if probability > 0.05:
        return False, dict(
            **facts,
            reason="The direction did not repeat reliably on the calibration split.",
        )
    power, gain = _gain(fit, cal, model)
    facts.update(background_power=power, calibration_gain=gain)
    if not np.isfinite(gain) or gain < np.log(10):
        return False, dict(
            **facts,
            reason="The shifted group did not outperform both skewed and heavy-tailed backgrounds.",
        )
    return True, dict(
        **facts,
        reason="A separate shifted group predicted the calibration readings better than the skewed and heavy-tailed backgrounds.",
    )
