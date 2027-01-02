"""Research-only opportunity, graph-cue and probability calibration heads.

All labels in this module come from guarded synthetic *training* episodes.
At inference the heads use only public candidate observations and receipts.
No native product changes, raw telemetry or installed-worker contract changes.
"""
from dataclasses import dataclass
import hashlib
import json
import math
from operator import mul
import random

from labs_scenarios import DOMAINS, FEATURE_DIM, KINDS, STOP, WAIT
from lab_decisions import cue

FIT_SEED = 580291
L2_GRID = (0.3, 0.08, 0.02, 0.005)
LBFGS_MAX_ITER = 35
LBFGS_MEMORY = 6
CALIBRATION_MAX_ITER = 30
CALIBRATION_BINS = 10
STAGE1_MAX_TREES = 16
STAGE2_MAX_TREES = 8
OOF_FOLDS = 2
OOF_STAGE1_MAX_TREES = 10
TREE_LR = 0.15
TREE_REG_LAMBDA = 12.0
TREE_MIN_LEAF = 24
HIST_QUANTILES = (0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875)


def _sigmoid(x):
    if x >= 0.:
        return 1. / (1. + math.exp(-x))
    v = math.exp(x)
    return v / (1. + v)


def _logit(p):
    p = min(1. - 1e-8, max(1e-8, p))
    return math.log(p / (1. - p))


def _median(vals):
    if not vals:
        return 0.
    ordered = sorted(vals)
    mid = len(ordered) // 2
    return ordered[mid] if len(ordered) % 2 else .5 * (ordered[mid - 1] + ordered[mid])


def calibration_summary(pairs):
    """Proper probability scores; ECE is a fixed-bin descriptive diagnostic.

    Pairs are (predicted probability, binary observed/training/audit target).
    This function has no training or policy-side effects.
    """
    pairs = list(pairs)
    if not pairs:
        return {"count": 0, "positive": 0, "brier": None, "ece": None,
                "log_loss": None, "prevalence": None, "mean_probability": None,
                "bins": []}
    groups = [[] for _ in range(CALIBRATION_BINS)]
    for p, y in pairs:
        if not math.isfinite(p) or not 0 <= p <= 1 or y not in (0, 1):
            raise ValueError("invalid probability/label")
        groups[min(int(p * CALIBRATION_BINS), CALIBRATION_BINS - 1)].append((p, y))
    n = len(pairs)
    brier = sum((p - y) ** 2 for p, y in pairs) / n
    loss = -sum(y * math.log(max(p, 1e-12)) +
                (1 - y) * math.log(max(1 - p, 1e-12)) for p, y in pairs) / n
    ece = 0.
    bins = []
    for index, g in enumerate(groups):
        mean_p = sum(p for p, _ in g) / len(g) if g else None
        observed = sum(y for _, y in g) / len(g) if g else None
        if g:
            ece += len(g) * abs(mean_p - observed) / n
        bins.append({"lower": index / CALIBRATION_BINS,
                     "upper": (index + 1) / CALIBRATION_BINS,
                     "count": len(g), "mean_probability": mean_p,
                     "observed_fraction": observed})
    pos = sum(y for _, y in pairs)
    return {"count": n, "positive": pos, "brier": brier, "ece": ece,
            "log_loss": loss, "prevalence": pos / n,
            "mean_probability": sum(p for p, _ in pairs) / n, "bins": bins}


def _history_features(history):
    n = len(history) + 1
    hits = sum(bool(hit) for aid, hit in history if aid not in (STOP, WAIT))
    misses = sum(not hit for aid, hit in history if aid not in (STOP, WAIT))
    waits = sum(aid == WAIT for aid, _ in history)
    return hits / n, misses / n, waits / n


def _cue_features(f):
    """Nonlinear interactions are fixed, shared by both ranking controls."""
    if len(f) != FEATURE_DIM:
        raise ValueError("wrong observation feature width")
    s, d, link, breadth, novel, persist, quality, attr, recency, *_ = f
    # Exclude explicitly group-specific receipt summaries in the individual
    # model. Both models retain identical public context and global receipts.
    return (*f[:9], *f[11:14], s * d, link * persist, novel * d,
            breadth * quality, link * attr, d * persist)


def _probes(candidates):
    return [c for c in candidates if 0 <= c.action_id < WAIT]


def _episode_stats(domain, probes):
    """Public within-episode cue statistics for shift-invariant candidate contrast."""
    n = len(probes)
    if n == 0:
        return (0.,) * 9, (0.,) * 9, {}, 0., 0.
    meds = tuple(_median([c.features[i] for c in probes]) for i in range(9))
    maxs = tuple(max(c.features[i] for c in probes) for i in range(9))
    cues = {c.action_id: cue(domain, c) for c in probes}
    cvals = sorted(cues.values())
    mid = n // 2
    c_med = cvals[mid] if n % 2 else .5 * (cvals[mid - 1] + cvals[mid])
    return meds, maxs, cues, c_med, cvals[-1]


def _plain_features(domain, c, history, probes=(), ep_stats=None):
    """Individual candidate features plus shift-invariant within-episode contrast.

    Excludes group identity and group-specific receipt summaries so the
    plain-vs-graph contrast remains strictly controlled.
    """
    base = _cue_features(c.features)
    s, d, link, breadth, novel, persist, quality, attr, _ = c.features[:9]
    extra_inter = (
        d * quality,
        link * quality,
        novel * persist,
        s * persist,
        breadth * persist,
        quality * attr,
        s * (1. - breadth),
        persist * (1. - quality),
        link * (1. - attr),
    )
    if ep_stats is None:
        ep_stats = _episode_stats(domain, probes if probes else (c,))
    meds, maxs, cues, c_med, c_max = ep_stats
    my_cue = cues.get(c.action_id, cue(domain, c))
    n = len(cues)
    rank = (sum(1 for v in cues.values() if v < my_cue) / (n - 1)) if n > 1 else .5
    rel_med = tuple(c.features[i] - meds[i] for i in range(9))
    rel_max = tuple(c.features[i] - maxs[i] for i in (0, 1, 2, 5, 6, 7))
    return (
        *base,
        *extra_inter,
        my_cue - c_med,
        my_cue - c_max,
        rank,
        *rel_med,
        *rel_max,
        *_history_features(history),
        *(float(c.kind == kind) for kind in KINDS[domain]),
    )


def _graph_features(domain, c, probes, history, ep_stats=None):
    # One-hop aggregate over *visible* nodes sharing the observed group key.
    # No true label of another unprobed node is available. The 2 receipt
    # features are public feedback accumulated by completed checks only.
    if ep_stats is None:
        ep_stats = _episode_stats(domain, probes)
    meds, _, cues, c_med, _ = ep_stats
    plain = _plain_features(domain, c, history, probes=probes, ep_stats=ep_stats)
    neighbors = [n for n in probes if n.action_id != c.action_id and n.group == c.group]
    count = len(neighbors)
    if count:
        nmean = tuple(sum(n.features[i] for n in neighbors) / count for i in range(9))
        ncue_mean = sum(cues[n.action_id] for n in neighbors) / count
        ncue_max = max(cues[n.action_id] for n in neighbors)
        grp_vs_med = tuple(nmean[i] - meds[i] for i in range(9))
        self_vs_grp = tuple(c.features[i] - nmean[i] for i in (0, 1, 2, 5, 6, 7))
    else:
        ncue_mean = 0.
        ncue_max = 0.
        grp_vs_med = (0.,) * 9
        self_vs_grp = (0.,) * 6
    rh, rm = c.features[9], c.features[10]
    my_cue = cues.get(c.action_id, cue(domain, c))
    return (
        *plain,
        rh,
        rm,
        rh - rm,
        rh / (rh + rm + .25),
        count / 9.,
        ncue_mean - c_med if count else 0.,
        ncue_max - c_med if count else 0.,
        my_cue - ncue_mean if count else 0.,
        *grp_vs_med,
        *self_vs_grp,
    )


def _stop_features(domain, candidates, history, pred):
    """Stage-2 remaining-opportunity features stacked on calibrated Stage-1 probabilities."""
    stop = next((c for c in candidates if c.action_id == STOP), None)
    if stop is None:
        raise ValueError("live observation is missing its STOP action")
    vis = _probes(candidates)
    probs = sorted(pred["plain_calibrated"].values(), reverse=True)
    gprobs = sorted(pred["graph_calibrated"].values(), reverse=True)
    p1 = probs[0] if probs else 0.
    p2 = probs[1] if len(probs) > 1 else 0.
    p_med = _median(probs)
    p_sum = sum(probs)
    p_any = 1. - math.prod(1. - p for p in probs) if probs else 0.
    g1 = gprobs[0] if gprobs else 0.
    g2 = gprobs[1] if len(gprobs) > 1 else 0.
    g_med = _median(gprobs)
    g_sum = sum(gprobs)
    g_any = 1. - math.prod(1. - p for p in gprobs) if gprobs else 0.

    # Clipped log-odds preserve tail sensitivity while staying bounded under shift.
    lp_any = max(-4., min(4., _logit(p_any)))
    lg_any = max(-4., min(4., _logit(g_any)))

    hits = sum(1 for aid, hit in history if aid not in (STOP, WAIT) and hit)
    misses = sum(1 for aid, hit in history if aid not in (STOP, WAIT) and not hit)
    waits = sum(1 for aid, _ in history if aid == WAIT)
    probes_taken = hits + misses
    # Buffered count, clock, and work budget are public. No future content.
    budget_left, stream_prog, pend_frac = stop.features[11], stop.features[12], stop.features[13]
    pending = float(any(c.action_id == WAIT for c in candidates))

    cue_vals = sorted((cue(domain, c) for c in vis), reverse=True)
    c1 = cue_vals[0] if cue_vals else 0.
    c_med = _median(cue_vals)
    c_gap = c1 - c_med
    rel_gaps = []
    for axis in range(9):
        vals = sorted((c.features[axis] for c in vis), reverse=True)
        rel_gaps.append((vals[0] - _median(vals)) if vals else 0.)
    n_vis = len(vis) / 10.

    return (
        p1, p2, p_sum, p_any, lp_any, p1 - p_med,
        g1, g2, g_sum, g_any, lg_any, g1 - g_med,
        p_any * (1. - pending),
        g_any * (1. - pending),
        pending,
        pend_frac,
        pending * pend_frac,
        budget_left,
        stream_prog,
        budget_left * p_any,
        budget_left * pend_frac,
        c1, c_gap, *rel_gaps,
        n_vis,
        hits / (probes_taken + 1.),
        misses / (probes_taken + 1.),
        waits / (len(history) + 1.),
        float(hits > 0),
        float(probes_taken == 0),
        probes_taken / 6.,
    )


def _null_features(domain, candidates, history, pred):
    """Within-episode probability and relative-contrast features for null detection.

    Avoids raw level means and unbounded log-odds that drift under global cue
    attenuation while retaining calibrated hit/opportunity summaries and public
    receipt ratios.
    """
    probs = sorted(pred["plain_calibrated"].values(), reverse=True)
    gprobs = sorted(pred["graph_calibrated"].values(), reverse=True)
    p1 = probs[0] if probs else 0.
    p2 = probs[1] if len(probs) > 1 else 0.
    p_sum = sum(probs)
    p_any = 1. - math.prod(1. - p for p in probs) if probs else 0.
    g1 = gprobs[0] if gprobs else 0.
    g2 = gprobs[1] if len(gprobs) > 1 else 0.
    g_sum = sum(gprobs)
    g_any = 1. - math.prod(1. - p for p in gprobs) if gprobs else 0.
    hits = sum(1 for aid, hit in history if aid not in (STOP, WAIT) and hit)
    misses = sum(1 for aid, hit in history if aid not in (STOP, WAIT) and not hit)
    probes_taken = hits + misses
    vis = _probes(candidates)
    cue_vals = sorted((cue(domain, c) for c in vis), reverse=True)
    c1 = cue_vals[0] if cue_vals else 0.
    c_med = _median(cue_vals)
    c_gap = c1 - c_med
    rel_gaps = []
    for axis in range(9):
        vals = sorted((c.features[axis] for c in vis), reverse=True)
        rel_gaps.append((vals[0] - _median(vals)) if vals else 0.)
    n_vis = len(vis) / 10.
    pending = float(any(c.action_id == WAIT for c in candidates))
    return (
        pred["stop_calibrated"], p1, p2, p_sum, p_any, g1, g2, g_sum, g_any,
        p_any * (1. - pending), g_any * (1. - pending),
        c1, c_gap, *rel_gaps, n_vis, pending,
        hits / (probes_taken + 1.), misses / (probes_taken + 1.),
        float(hits > 0), float(probes_taken == 0),
    )


@dataclass(frozen=True)
class ResidualTree:
    """Depth-2 histogram-boosted residual tree in pure Python."""
    f0: int
    t0: float
    fl: int
    tl: float
    vll: float
    vlr: float
    fr: int
    tr: float
    vrl: float
    vrr: float

    def evaluate(self, scaled):
        if scaled[self.f0] <= self.t0:
            return self.vll if scaled[self.fl] <= self.tl else self.vlr
        return self.vrl if scaled[self.fr] <= self.tr else self.vrr

    def to_dict(self):
        return {
            "f0": self.f0, "t0": self.t0,
            "fl": self.fl, "tl": self.tl, "vll": self.vll, "vlr": self.vlr,
            "fr": self.fr, "tr": self.tr, "vrl": self.vrl, "vrr": self.vrr,
        }


@dataclass(frozen=True)
class BinaryModel:
    center: tuple
    scale: tuple
    coefficients: tuple  # last element is the intercept
    calibration_slope: float = 1.
    calibration_intercept: float = 0.
    trees: tuple = ()

    def logit(self, features):
        if len(features) != len(self.center):
            raise ValueError("wrong auxiliary feature width")
        if self.trees:
            scaled = tuple((x - m) / s for x, m, s in zip(features, self.center, self.scale))
            u = self.coefficients[-1] + sum(map(mul, self.coefficients[:-1], scaled))
            for tree in self.trees:
                u += tree.evaluate(scaled)
            return u
        return self.coefficients[-1] + sum(
            w * (x - m) / s for w, x, m, s in
            zip(self.coefficients[:-1], features, self.center, self.scale))

    def scores(self, features):
        v = self.logit(features)
        return _sigmoid(v), _sigmoid(self.calibration_slope * v + self.calibration_intercept)

    def to_dict(self):
        payload = {"center": list(self.center), "scale": list(self.scale),
                   "coefficients": list(self.coefficients),
                   "calibration_slope": self.calibration_slope,
                   "calibration_intercept": self.calibration_intercept}
        if self.trees:
            payload["trees"] = [tree.to_dict() for tree in self.trees]
        return payload


def fit_platt(values):
    """Monotone probability calibration on reserved scalar logit/label pairs."""
    if not values or any(not math.isfinite(z) or y not in (0, 1) for z, y in values):
        raise ValueError("invalid calibration sample")
    cn = len(values)
    cm = sum(z for z, _ in values) / cn
    cs = max(.25, math.sqrt(sum((z - cm) ** 2 for z, _ in values) / cn))
    crows = [((z - cm) / cs, y) for z, y in values]
    slope, intercept = cs, cm
    reg = 1e-4

    def objective(s, b):
        total = .5 * reg * s * s
        for z, y in crows:
            u = s * z + b
            if u >= 0.:
                total += (u + math.log1p(math.exp(-u)) - y * u) / cn
            else:
                total += (math.log1p(math.exp(u)) - y * u) / cn
        return total

    current = objective(slope, intercept)
    for _ in range(CALIBRATION_MAX_ITER):
        g1 = reg * slope
        g2 = 0.
        h11 = reg
        h12 = 0.
        h22 = 1e-6
        for z, y in crows:
            p = _sigmoid(slope * z + intercept)
            error = p - y
            weight = p * (1. - p)
            g1 += error * z / cn
            g2 += error / cn
            h11 += weight * z * z / cn
            h12 += weight * z / cn
            h22 += weight / cn
        det = h11 * h22 - h12 * h12
        if det <= 1e-12:
            break
        ds = (h22 * g1 - h12 * g2) / det
        db = (-h12 * g1 + h11 * g2) / det
        if abs(ds) < 1e-9 and abs(db) < 1e-9:
            break
        step = 1.
        while step >= 1e-4:
            # Preserve score ordering (nonnegative slope), except ties.
            ns = max(0.001, slope - step * ds)
            nb = intercept - step * db
            nv = objective(ns, nb)
            if nv <= current + 1e-12:
                slope, intercept, current = ns, nb, nv
                break
            step *= .5
        else:
            break
    a = slope / cs
    b = intercept - a * cm
    return a, b


def _fit_lbfgs(scaled_rows, width, l2, *, init=None, max_iter=LBFGS_MAX_ITER):
    """Deterministic pure-Python L-BFGS for convex L2-regularized logistic regression."""
    n = len(scaled_rows)
    if init is None:
        w = [0.] * (width + 1)
        pos = sum(y for _, y in scaled_rows)
        w[-1] = _logit((pos + .5) / (n + 1.))
    else:
        w = list(init)
    xs = [x for x, _ in scaled_rows]
    ys = [y for _, y in scaled_rows]
    inv_n = 1. / n

    def loss_and_grad(vec):
        w_feat = vec[:-1]
        b = vec[-1]
        loss = 0.
        g = [0.] * (width + 1)
        for x, y in zip(xs, ys):
            u = b + sum(map(mul, w_feat, x))
            if u >= 0.:
                e = math.exp(-u)
                loss += u + math.log1p(e) - y * u
                p = 1. / (1. + e)
            else:
                e = math.exp(u)
                loss += math.log1p(e) - y * u
                p = e / (1. + e)
            err = p - y
            for j in range(width):
                g[j] += err * x[j]
            g[-1] += err
        loss *= inv_n
        for j in range(width):
            wj = vec[j]
            loss += .5 * l2 * wj * wj
            g[j] = g[j] * inv_n + l2 * wj
        g[-1] *= inv_n
        return loss, g

    s_hist, y_hist, rho_hist = [], [], []
    f, g = loss_and_grad(w)
    updates = 0
    for _ in range(max_iter):
        gnorm = math.sqrt(sum(map(mul, g, g)))
        if gnorm < 1e-5:
            break
        q = list(g)
        alphas = []
        for s_k, y_k, rho_k in zip(reversed(s_hist), reversed(y_hist), reversed(rho_hist)):
            a = rho_k * sum(map(mul, s_k, q))
            alphas.append(a)
            for j in range(width + 1):
                q[j] -= a * y_k[j]
        if y_hist:
            sy = sum(map(mul, s_hist[-1], y_hist[-1]))
            yy = sum(map(mul, y_hist[-1], y_hist[-1]))
            gamma = sy / max(yy, 1e-12)
        else:
            gamma = 1. / max(gnorm, 1.)
        r = [gamma * qi for qi in q]
        for s_k, y_k, rho_k, a in zip(s_hist, y_hist, rho_hist, reversed(alphas)):
            beta = rho_k * sum(map(mul, y_k, r))
            diff = a - beta
            for j in range(width + 1):
                r[j] += s_k[j] * diff
        d = [-ri for ri in r]
        dg = sum(map(mul, d, g))
        if dg >= 0.:
            d = [-gi for gi in g]
            dg = -gnorm * gnorm
            s_hist.clear()
            y_hist.clear()
            rho_hist.clear()
        step = 1.
        while step >= 1e-6:
            wn = [wi + step * di for wi, di in zip(w, d)]
            fn, gn = loss_and_grad(wn)
            if fn <= f + 1e-4 * step * dg:
                break
            step *= .5
        else:
            break
        updates += 1
        sk = [wn[j] - w[j] for j in range(width + 1)]
        yk = [gn[j] - g[j] for j in range(width + 1)]
        sy = sum(map(mul, sk, yk))
        if sy > 1e-12:
            if len(s_hist) == LBFGS_MEMORY:
                s_hist.pop(0)
                y_hist.pop(0)
                rho_hist.pop(0)
            s_hist.append(sk)
            y_hist.append(yk)
            rho_hist.append(1. / sy)
        w, f, g = wn, fn, gn
    return w, updates


def _prepare_bins(xs, width):
    """Pre-bin standardized features into quantile histograms for fast splitting."""
    n = len(xs)
    thresholds = []
    col_bins = []
    for f in range(width):
        col = [x[f] for x in xs]
        ordered = sorted(col)
        ts = []
        for q in HIST_QUANTILES:
            v = ordered[min(n - 1, int(q * n))]
            if not ts or v > ts[-1] + 1e-6:
                ts.append(v)
        thresholds.append(tuple(ts))
        k = len(ts)
        if k == 0:
            col_bins.append([0] * n)
        else:
            bins = []
            for v in col:
                b = 0
                while b < k and v > ts[b]:
                    b += 1
                bins.append(b)
            col_bins.append(bins)
    return thresholds, col_bins


def _hist_best_split(col_bins, thresholds, gs, hs, idxs, width, reg_lambda, min_leaf):
    n_idx = len(idxs)
    if n_idx < 2 * min_leaf:
        return None
    tot_g = sum(gs[i] for i in idxs)
    tot_h = sum(hs[i] for i in idxs)
    base_gain = (tot_g * tot_g) / (tot_h + reg_lambda)
    best_gain = 1e-6
    best_f = -1
    best_b = 0
    for f in range(width):
        ts = thresholds[f]
        nb = len(ts) + 1
        if nb <= 1:
            continue
        bg = [0.] * nb
        bh = [0.] * nb
        bc = [0] * nb
        fbins = col_bins[f]
        for i in idxs:
            b = fbins[i]
            bg[b] += gs[i]
            bh[b] += hs[i]
            bc[b] += 1
        lg = lh = 0.
        lc = 0
        for b in range(nb - 1):
            lg += bg[b]
            lh += bh[b]
            lc += bc[b]
            rc = n_idx - lc
            if lc < min_leaf or rc < min_leaf:
                continue
            rg = tot_g - lg
            rh = tot_h - lh
            gain = (lg * lg) / (lh + reg_lambda) + (rg * rg) / (rh + reg_lambda) - base_gain
            if gain > best_gain:
                best_gain = gain
                best_f = f
                best_b = b
    if best_f < 0:
        return None
    fbins = col_bins[best_f]
    left = [i for i in idxs if fbins[i] <= best_b]
    right = [i for i in idxs if fbins[i] > best_b]
    return best_f, thresholds[best_f][best_b], left, right


def _leaf_value(gs, hs, idxs, reg_lambda, lr):
    if not idxs:
        return 0.
    g = sum(gs[i] for i in idxs)
    h = sum(hs[i] for i in idxs)
    return -lr * max(-2.5, min(2.5, g / (h + reg_lambda)))


def _fit_binary(rows, calibration, *, max_trees=0, cal_select=True):
    """Fit warm-started L-BFGS linear base + optional calibration-gated residual trees."""
    if not rows or not calibration:
        raise ValueError("missing training/calibration rows")
    n = len(rows)
    width = len(rows[0][0])
    mean = tuple(sum(x[i] for x, _ in rows) / n for i in range(width))
    # Floor avoids exploding near-constant candidate features on shifted data.
    scale = tuple(max(.05, math.sqrt(sum((x[i] - mean[i]) ** 2 for x, _ in rows) / n))
                  for i in range(width))
    scaled_train = [(tuple((a - b) / s for a, b, s in zip(x, mean, scale)), y) for x, y in rows]
    scaled_cal = [(tuple((a - b) / s for a, b, s in zip(x, mean, scale)), y) for x, y in calibration]

    total_updates = 0
    if cal_select:
        best_ll = float("inf")
        best_w = None
        best_ab = (1., 0.)
        best_l2 = L2_GRID[0]
        warm = None
        for l2 in L2_GRID:
            w, iters = _fit_lbfgs(scaled_train, width, l2, init=warm)
            total_updates += iters
            warm = w
            w_feat, bias = w[:-1], w[-1]
            cvals = [(bias + sum(map(mul, w_feat, x)), y) for x, y in scaled_cal]
            a, b = fit_platt(cvals)
            ll = calibration_summary([(_sigmoid(a * z + b), y) for z, y in cvals])["log_loss"]
            if ll < best_ll:
                best_ll = ll
                best_w = tuple(w)
                best_ab = (a, b)
                best_l2 = l2
    else:
        best_l2 = 0.04
        w, iters = _fit_lbfgs(scaled_train, width, best_l2)
        total_updates += iters
        best_w = tuple(w)
        w_feat, bias = best_w[:-1], best_w[-1]
        cvals = [(bias + sum(map(mul, w_feat, x)), y) for x, y in scaled_cal]
        cal_pos = sum(y for _, y in scaled_cal)
        if 0 < cal_pos < len(scaled_cal):
            best_ab = fit_platt(cvals)
        else:
            best_ab = (1., 0.)
        best_ll = calibration_summary([(_sigmoid(best_ab[0] * z + best_ab[1]), y) for z, y in cvals])["log_loss"]

    best_trees = ()
    min_leaf = max(4, min(TREE_MIN_LEAF, n // 12))
    if max_trees > 0 and n >= 2 * min_leaf:
        xs = [x for x, _ in scaled_train]
        ys = [y for _, y in scaled_train]
        thresholds, col_bins = _prepare_bins(xs, width)
        w_feat, bias = best_w[:-1], best_w[-1]
        train_logits = [bias + sum(map(mul, w_feat, x)) for x in xs]
        cal_logits = [bias + sum(map(mul, w_feat, x)) for x, _ in scaled_cal]
        cal_ys = [y for _, y in scaled_cal]
        cal_both_classes = 0 < sum(cal_ys) < len(cal_ys)
        all_idxs = list(range(n))
        trees = []
        for _ in range(max_trees):
            ps = [_sigmoid(u) for u in train_logits]
            gs = [p - y for p, y in zip(ps, ys)]
            hs = [max(1e-4, p * (1. - p)) for p in ps]
            root = _hist_best_split(col_bins, thresholds, gs, hs, all_idxs, width, TREE_REG_LAMBDA, min_leaf)
            if root is None:
                break
            f0, t0, left, right = root
            lsplit = _hist_best_split(col_bins, thresholds, gs, hs, left, width, TREE_REG_LAMBDA, min_leaf)
            if lsplit is None:
                fl, tl = f0, t0
                v = _leaf_value(gs, hs, left, TREE_REG_LAMBDA, TREE_LR)
                vll = vlr = v
            else:
                fl, tl, ll_i, lr_i = lsplit
                vll = _leaf_value(gs, hs, ll_i, TREE_REG_LAMBDA, TREE_LR)
                vlr = _leaf_value(gs, hs, lr_i, TREE_REG_LAMBDA, TREE_LR)
            rsplit = _hist_best_split(col_bins, thresholds, gs, hs, right, width, TREE_REG_LAMBDA, min_leaf)
            if rsplit is None:
                fr, tr = f0, t0
                v = _leaf_value(gs, hs, right, TREE_REG_LAMBDA, TREE_LR)
                vrl = vrr = v
            else:
                fr, tr, rl_i, rr_i = rsplit
                vrl = _leaf_value(gs, hs, rl_i, TREE_REG_LAMBDA, TREE_LR)
                vrr = _leaf_value(gs, hs, rr_i, TREE_REG_LAMBDA, TREE_LR)
            tree = ResidualTree(f0, t0, fl, tl, vll, vlr, fr, tr, vrl, vrr)
            trees.append(tree)
            total_updates += 1
            for i in range(n):
                train_logits[i] += tree.evaluate(xs[i])
            for i, (cx, _) in enumerate(scaled_cal):
                cal_logits[i] += tree.evaluate(cx)
            cvals = list(zip(cal_logits, cal_ys))
            a, b = fit_platt(cvals) if cal_both_classes else (1., 0.)
            ll = calibration_summary([(_sigmoid(a * z + b), y) for z, y in cvals])["log_loss"]
            if ll < best_ll - 1e-4:
                best_ll = ll
                best_trees = tuple(trees)
                best_ab = (a, b)

    model = BinaryModel(mean, scale, best_w, best_ab[0], best_ab[1], best_trees)
    raw, cal = [], []
    for x, y in calibration:
        p, q = model.scores(x)
        raw.append((p, y))
        cal.append((q, y))
    report = {
        "training_rows": n,
        "training_positive": sum(y for _, y in rows),
        "calibration_rows": len(calibration),
        "calibration_positive": sum(y for _, y in calibration),
        "l2": best_l2,
        "residual_trees": len(best_trees),
        "training_updates": total_updates,
        "calibration_updates": CALIBRATION_MAX_ITER,
        "feature_count": width,
        "calibration_raw": calibration_summary(raw),
        "calibration_calibrated": calibration_summary(cal),
    }
    return model, report


def _collect_traces(scenarios, seed):
    """Collect deterministic train-only trajectories shared across Stage 1 and Stage 2."""
    traces = {d: [] for d in DOMAINS}
    counts = {d: {"episodes": 0, "observations": 0, "teacher_actions": 0, "random_actions": 0}
              for d in DOMAINS}
    rng = random.Random(seed)
    for s in scenarios:
        if s.split != "train":
            raise ValueError("auxiliary label access is train-only")
        d = s.domain
        ep = s.new_episode()
        history = []
        counts[d]["episodes"] += 1
        if ep._scenario.split != "train":
            raise ValueError("auxiliary oracle is train-only")
        y_null = int(ep._feasible(0, set()) == 0)
        steps = []
        while not ep.done:
            candidates = ep.observe()
            probes = _probes(candidates)
            if ep._scenario.split != "train":
                raise ValueError("auxiliary oracle is train-only")
            ep_stats = _episode_stats(d, probes)
            probe_rows = []
            for c in probes:
                y = int(s._items[c.action_id].target)
                pf = _plain_features(d, c, history, probes=probes, ep_stats=ep_stats)
                gf = _graph_features(d, c, probes, history, ep_stats=ep_stats)
                probe_rows.append((c.action_id, pf, gf, y))
            # STOP supervision measures remaining budget-feasible opportunities incl future.
            y_stop = int(ep._feasible(ep.turn, ep._checked) > 0)
            steps.append((candidates, tuple(history), probe_rows, y_stop, y_null))
            counts[d]["observations"] += 1
            # Collect off-teacher trajectories and keep some null cases alive
            # long enough to observe negative receipts. No held-out rollout.
            teacher = ep.oracle_action()
            choices = [c.action_id for c in candidates if c.action_id != STOP]
            if choices and rng.random() < .35:
                action = rng.choice(choices)
                counts[d]["random_actions"] += 1
            else:
                action = teacher
                counts[d]["teacher_actions"] += 1
            result = ep.step(action)
            history.append((action, result.hit))
        traces[d].append(steps)
    return traces, counts


def _identity(s):
    # Scenario IDs omit the generator seed. Fingerprint content to detect
    # exact case reuse across the separate train and calibration populations.
    if s.split != "train":
        raise ValueError("auxiliary fit requires train-only scenarios")
    return hashlib.sha256(repr((s.domain, s.budget, s._items)).encode()).hexdigest()


@dataclass(frozen=True)
class AuxiliaryModels:
    heads: dict

    def predict(self, domain, candidates, history):
        """Observation-only predictions, independent of scenario and labels."""
        if domain not in self.heads:
            raise ValueError("unknown domain")
        probes = _probes(candidates)
        result = {k: {} for k in ("plain_raw", "plain_calibrated", "graph_raw", "graph_calibrated")}
        models = self.heads[domain]
        ep_stats = _episode_stats(domain, probes)
        for c in probes:
            for k, features in (
                ("plain", _plain_features(domain, c, history, probes=probes, ep_stats=ep_stats)),
                ("graph", _graph_features(domain, c, probes, history, ep_stats=ep_stats)),
            ):
                p, q = models[k].scores(features)
                result[k + "_raw"][c.action_id] = p
                result[k + "_calibrated"][c.action_id] = q
        result["stop_raw"], result["stop_calibrated"] = models["stop"].scores(
            _stop_features(domain, candidates, history, result))
        if "null" in models:
            result["null_raw"], result["null_calibrated"] = models["null"].scores(
                _null_features(domain, candidates, history, result))
        return result

    def to_dict(self):
        return {d: {name: model.to_dict() for name, model in hs.items()}
                for d, hs in self.heads.items()}


def fit_auxiliary(train_scenarios, calib_scenarios):
    train = tuple(train_scenarios)
    cal = tuple(calib_scenarios)
    ti = [_identity(s) for s in train]
    ci = [_identity(s) for s in cal]
    if len(set(ti)) != len(ti) or len(set(ci)) != len(ci) or set(ti) & set(ci):
        raise ValueError("duplicate or overlapping auxiliary training/calibration scenarios")
    train_traces, train_counts = _collect_traces(train, FIT_SEED)
    cal_traces, cal_counts = _collect_traces(cal, FIT_SEED + 1)

    heads = {}
    results = {}
    for d in DOMAINS:
        heads[d] = {}
        results[d] = {}
        t_plain = [(pf, y) for ep in train_traces[d] for _, _, prs, _, _ in ep for _, pf, _, y in prs]
        t_graph = [(gf, y) for ep in train_traces[d] for _, _, prs, _, _ in ep for _, _, gf, y in prs]
        c_plain = [(pf, y) for ep in cal_traces[d] for _, _, prs, _, _ in ep for _, pf, _, y in prs]
        c_graph = [(gf, y) for ep in cal_traces[d] for _, _, prs, _, _ in ep for _, _, gf, y in prs]

        heads[d]["plain"], results[d]["plain"] = _fit_binary(
            t_plain, c_plain, max_trees=STAGE1_MAX_TREES)
        heads[d]["graph"], results[d]["graph"] = _fit_binary(
            t_graph, c_graph, max_trees=STAGE1_MAX_TREES)

        # Out-of-fold Stage-1 predictions on train episodes prevent in-sample
        # stacking overconfidence in Stage-2 STOP and NULL heads.
        n_ep = len(train_traces[d])
        use_oof = n_ep >= OOF_FOLDS
        oof_stop_rows = []
        oof_ep_packs = []
        if use_oof:
            for fold in range(OOF_FOLDS):
                tr_ep = [train_traces[d][i] for i in range(n_ep) if i % OOF_FOLDS != fold]
                va_ep = [train_traces[d][i] for i in range(n_ep) if i % OOF_FOLDS == fold]
                fp = [(pf, y) for ep in tr_ep for _, _, prs, _, _ in ep for _, pf, _, y in prs]
                fg = [(gf, y) for ep in tr_ep for _, _, prs, _, _ in ep for _, _, gf, y in prs]
                vp = [(pf, y) for ep in va_ep for _, _, prs, _, _ in ep for _, pf, _, y in prs]
                vg = [(gf, y) for ep in va_ep for _, _, prs, _, _ in ep for _, _, gf, y in prs]
                mp, _ = _fit_binary(fp, vp, max_trees=OOF_STAGE1_MAX_TREES, cal_select=False)
                mg, _ = _fit_binary(fg, vg, max_trees=OOF_STAGE1_MAX_TREES, cal_select=False)
                for ep in va_ep:
                    pack = []
                    for cands, hist, prs, y_stop, y_null in ep:
                        pred = {
                            "plain_calibrated": {aid: mp.scores(pf)[1] for aid, pf, _, _ in prs},
                            "graph_calibrated": {aid: mg.scores(gf)[1] for aid, _, gf, _ in prs},
                        }
                        sf = _stop_features(d, cands, hist, pred)
                        oof_stop_rows.append((sf, y_stop))
                        pack.append((cands, hist, pred, sf, y_stop, y_null))
                    oof_ep_packs.append(pack)
        else:
            for ep in train_traces[d]:
                pack = []
                for cands, hist, prs, y_stop, y_null in ep:
                    pred = {
                        "plain_calibrated": {aid: heads[d]["plain"].scores(pf)[1] for aid, pf, _, _ in prs},
                        "graph_calibrated": {aid: heads[d]["graph"].scores(gf)[1] for aid, _, gf, _ in prs},
                    }
                    sf = _stop_features(d, cands, hist, pred)
                    oof_stop_rows.append((sf, y_stop))
                    pack.append((cands, hist, pred, sf, y_stop, y_null))
                oof_ep_packs.append(pack)

        cal_stop_rows = []
        cal_ep_packs = []
        for ep in cal_traces[d]:
            pack = []
            for cands, hist, prs, y_stop, y_null in ep:
                pred = {
                    "plain_calibrated": {aid: heads[d]["plain"].scores(pf)[1] for aid, pf, _, _ in prs},
                    "graph_calibrated": {aid: heads[d]["graph"].scores(gf)[1] for aid, _, gf, _ in prs},
                }
                sf = _stop_features(d, cands, hist, pred)
                cal_stop_rows.append((sf, y_stop))
                pack.append((cands, hist, pred, sf, y_stop, y_null))
            cal_ep_packs.append(pack)

        heads[d]["stop"], results[d]["stop"] = _fit_binary(
            oof_stop_rows, cal_stop_rows, max_trees=STAGE2_MAX_TREES)

        oof_null_rows = []
        if use_oof:
            for fold in range(OOF_FOLDS):
                tr_s = [(sf, ys) for idx, ep in enumerate(oof_ep_packs) if idx % OOF_FOLDS != fold
                        for _, _, _, sf, ys, _ in ep]
                va_s = [(sf, ys) for idx, ep in enumerate(oof_ep_packs) if idx % OOF_FOLDS == fold
                        for _, _, _, sf, ys, _ in ep]
                ms, _ = _fit_binary(tr_s, va_s, max_trees=STAGE2_MAX_TREES, cal_select=False)
                for idx, ep in enumerate(oof_ep_packs):
                    if idx % OOF_FOLDS != fold:
                        continue
                    for cands, hist, pred, sf, _, y_null in ep:
                        full_pred = {**pred, "stop_calibrated": ms.scores(sf)[1]}
                        oof_null_rows.append((_null_features(d, cands, hist, full_pred), y_null))
        else:
            for ep in oof_ep_packs:
                for cands, hist, pred, sf, _, y_null in ep:
                    full_pred = {**pred, "stop_calibrated": heads[d]["stop"].scores(sf)[1]}
                    oof_null_rows.append((_null_features(d, cands, hist, full_pred), y_null))

        cal_null_rows = []
        for ep in cal_ep_packs:
            for cands, hist, pred, sf, _, y_null in ep:
                full_pred = {**pred, "stop_calibrated": heads[d]["stop"].scores(sf)[1]}
                cal_null_rows.append((_null_features(d, cands, hist, full_pred), y_null))

        heads[d]["null"], results[d]["null"] = _fit_binary(
            oof_null_rows, cal_null_rows, max_trees=STAGE2_MAX_TREES)

    models = AuxiliaryModels(heads)
    report = {
        "training_trajectories": train_counts,
        "calibration_trajectories": cal_counts,
        "fit_seed": FIT_SEED,
        "training_population_sha256": hashlib.sha256(json.dumps(ti).encode()).hexdigest(),
        "calibration_population_sha256": hashlib.sha256(json.dumps(ci).encode()).hexdigest(),
        "heads": results,
    }
    return models, report
