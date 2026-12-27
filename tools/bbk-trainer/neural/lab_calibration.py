"""Research-only opportunity, graph-cue and probability calibration heads.

All labels in this module come from guarded synthetic *training* episodes.
At inference the heads use only public candidate observations and receipts.
No native product changes, raw telemetry or installed-worker contract changes.
"""
from dataclasses import dataclass
import hashlib
import json
import math
import random

from labs_scenarios import DOMAINS, FEATURE_DIM, KINDS, STOP, WAIT
from lab_decisions import cue

FIT_SEED = 580291
FIT_EPOCHS = 16
L2 = 0.001
CALIBRATION_EPOCHS = 200
CALIBRATION_BINS = 10


def _sigmoid(x):
    if x >= 0.:
        return 1. / (1. + math.exp(-x))
    v = math.exp(x)
    return v / (1. + v)


def _logit(p):
    p = min(1. - 1e-8, max(1e-8, p))
    return math.log(p / (1. - p))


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
    brier = sum((p-y)**2 for p,y in pairs) / n
    loss = -sum(y * math.log(max(p, 1e-12)) +
                (1-y) * math.log(max(1-p, 1e-12)) for p,y in pairs) / n
    ece = 0.
    bins = []
    for index, g in enumerate(groups):
        mean_p = sum(p for p,_ in g) / len(g) if g else None
        observed = sum(y for _,y in g) / len(g) if g else None
        if g:
            ece += len(g) * abs(mean_p - observed) / n
        bins.append({"lower": index / CALIBRATION_BINS,
                     "upper": (index + 1) / CALIBRATION_BINS,
                     "count": len(g), "mean_probability": mean_p,
                     "observed_fraction": observed})
    pos = sum(y for _,y in pairs)
    return {"count": n, "positive": pos, "brier": brier, "ece": ece,
            "log_loss": loss, "prevalence": pos/n,
            "mean_probability": sum(p for p,_ in pairs)/n, "bins": bins}


def _history_features(history):
    n = len(history) + 1
    hits = sum(bool(hit) for aid,hit in history if aid not in (STOP, WAIT))
    misses = sum(not hit for aid,hit in history if aid not in (STOP, WAIT))
    waits = sum(aid == WAIT for aid,_ in history)
    return hits/n, misses/n, waits/n


def _cue_features(f):
    """Nonlinear interactions are fixed, shared by both ranking controls."""
    if len(f) != FEATURE_DIM:
        raise ValueError("wrong observation feature width")
    s,d,link,breadth,novel,persist,quality,attr,recency,*_ = f
    # Exclude explicitly group-specific receipt summaries in the individual
    # model. Both models retain identical public context and global receipts.
    return (*f[:9], *f[11:14], s*d, link*persist, novel*d,
            breadth*quality, link*attr, d*persist)


def _probes(candidates):
    return [c for c in candidates if 0 <= c.action_id < WAIT]


def _plain_features(domain, c, history):
    return (*_cue_features(c.features), *_history_features(history),
            *(float(c.kind == kind) for kind in KINDS[domain]))


def _graph_features(domain, c, probes, history):
    # One-hop aggregate over *visible* nodes sharing the observed group key.
    # No true label of another unprobed node is available. The 2 receipt
    # features are public feedback accumulated by completed checks only.
    neighbors = [n.features for n in probes
                 if n.action_id != c.action_id and n.group == c.group]
    count = len(neighbors)
    mean = tuple(sum(f[i] for f in neighbors)/count if count else 0.
                 for i in range(9))
    maximum = tuple(max((f[i] for f in neighbors), default=0.) for i in range(9))
    return (*_plain_features(domain, c, history), c.features[9], c.features[10],
            count / 9., *mean, *maximum)


def _stop_features(candidates, history):
    probes = _probes(candidates)
    stop = next((c for c in candidates if c.action_id == STOP), None)
    if stop is None:
        raise ValueError("live observation is missing its STOP action")
    n = len(probes)
    mean = tuple(sum(c.features[i] for c in probes)/n if n else 0.
                 for i in range(9))
    maximum = tuple(max((c.features[i] for c in probes), default=0.) for i in range(9))
    # Buffered count, clock, and work budget are public. No future content.
    return (*_cue_features(stop.features), *stop.features[9:11],
            *_history_features(history), n/10.,
            float(any(c.action_id == WAIT for c in candidates)),
            *mean, *maximum)


@dataclass(frozen=True)
class BinaryModel:
    center: tuple
    scale: tuple
    coefficients: tuple  # last element is the intercept
    calibration_slope: float = 1.
    calibration_intercept: float = 0.

    def logit(self, features):
        if len(features) != len(self.center):
            raise ValueError("wrong auxiliary feature width")
        return self.coefficients[-1] + sum(
            w * (x-m) / s for w,x,m,s in
            zip(self.coefficients[:-1], features, self.center, self.scale))

    def scores(self, features):
        v = self.logit(features)
        return _sigmoid(v), _sigmoid(self.calibration_slope*v + self.calibration_intercept)

    def to_dict(self):
        return {"center": list(self.center), "scale": list(self.scale),
                "coefficients": list(self.coefficients),
                "calibration_slope": self.calibration_slope,
                "calibration_intercept": self.calibration_intercept}


def fit_platt(values):
    """Monotone probability calibration on reserved scalar logit/label pairs."""
    if not values or any(not math.isfinite(z) or y not in (0,1) for z,y in values):
        raise ValueError("invalid calibration sample")
    cn = len(values); cm = sum(z for z,_ in values)/cn
    cs = max(.25, math.sqrt(sum((z-cm)**2 for z,_ in values)/cn))
    crows = [((z-cm)/cs,y) for z,y in values]
    slope, intercept = cs, cm
    for _ in range(CALIBRATION_EPOCHS):
        g1,g2 = 0.,0.
        for z,y in crows:
            error = _sigmoid(slope*z + intercept)-y
            g1 += error*z; g2 += error
        # Preserve score ordering (nonnegative slope), except ties.
        slope = max(0.001, slope - .15*(g1/cn+.0001*slope))
        intercept -= .15*g2/cn
    a = slope/cs; b = intercept - a*cm
    return a, b


def _fit_binary(rows, calibration):
    if not rows or not calibration:
        raise ValueError("missing training/calibration rows")
    n = len(rows); width = len(rows[0][0])
    mean = tuple(sum(x[i] for x,_ in rows)/n for i in range(width))
    # Floor avoids exploding near-constant candidate features on shifted data.
    scale = tuple(max(.05, math.sqrt(sum((x[i]-mean[i])**2 for x,_ in rows)/n))
                  for i in range(width))
    scaled = [(tuple((a-b)/s for a,b,s in zip(x,mean,scale)), y) for x,y in rows]
    w = [0.] * (width+1)
    w[-1] = _logit((sum(y for _,y in rows)+.5)/(n+1.))
    rng = random.Random(FIT_SEED)
    for epoch in range(FIT_EPOCHS):
        order = list(range(n)); rng.shuffle(order)
        lr = .025 / math.sqrt(1. + epoch/4.)
        # Stochastic logistic updates; leave the intercept unregularized.
        shrink = 1. - lr*L2
        for i in order:
            x,y = scaled[i]
            residual = y - _sigmoid(w[-1] + sum(a*b for a,b in zip(w[:-1],x)))
            step = lr * residual
            w[:-1] = [shrink*a + step*b for a,b in zip(w[:-1],x)]
            w[-1] += step
    fitted = BinaryModel(mean,scale,tuple(w))
    # Platt calibration fits only slope/intercept on a separate episode split.
    # Standardized logits keep the fixed gradient steps numerically bounded.
    values = [(fitted.logit(x),y) for x,y in calibration]
    cn = len(values)
    a,b = fit_platt(values)
    model = BinaryModel(mean,scale,tuple(w),a,b)
    raw,cal = [],[]
    for x,y in calibration:
        p,q = model.scores(x)
        raw.append((p,y)); cal.append((q,y))
    report = {"training_rows": n,
              "training_positive": sum(y for _,y in rows),
              "calibration_rows": cn,
              "calibration_positive": sum(y for _,y in calibration),
              "training_epochs": FIT_EPOCHS,
              "training_updates": FIT_EPOCHS*n,
              "calibration_updates": CALIBRATION_EPOCHS,
              "feature_count": width,
              "calibration_raw": calibration_summary(raw),
              "calibration_calibrated": calibration_summary(cal)}
    return model,report


def _training_rows(scenarios, seed):
    """Supervised rows from teacher + random rollouts; guard train access."""
    buckets = {d:{k:[] for k in ("plain","graph","stop")} for d in DOMAINS}
    counts = {d:{"episodes":0,"observations":0,"teacher_actions":0,"random_actions":0}
              for d in DOMAINS}
    rng = random.Random(seed)
    for s in scenarios:
        if s.split != "train":
            raise ValueError("auxiliary label access is train-only")
        d = s.domain
        ep = s.new_episode(); history = []
        counts[d]["episodes"] += 1
        while not ep.done:
            candidates = ep.observe(); probes = _probes(candidates)
            # Only training rows can access hidden labels. STOP supervision
            # measures remaining budget-feasible opportunities incl future.
            if ep._scenario.split != "train":
                raise ValueError("auxiliary oracle is train-only")
            for c in probes:
                y = int(s._items[c.action_id].target)
                buckets[d]["plain"].append((_plain_features(d,c,history),y))
                buckets[d]["graph"].append((_graph_features(d,c,probes,history),y))
            ystop = int(ep._feasible(ep.turn, ep._checked) > 0)
            buckets[d]["stop"].append((_stop_features(candidates,history),ystop))
            counts[d]["observations"] += 1
            # Collect off-teacher trajectories and keep some null cases alive
            # long enough to observe negative receipts. No held-out rollout.
            teacher = ep.oracle_action()
            choices = [c.action_id for c in candidates if c.action_id != STOP]
            if choices and rng.random() < .35:
                action = rng.choice(choices); counts[d]["random_actions"] += 1
            else:
                action = teacher; counts[d]["teacher_actions"] += 1
            result = ep.step(action)
            history.append((action,result.hit))
    return buckets, counts


def _identity(s):
    # Scenario IDs omit the generator seed. Fingerprint content to detect
    # exact case reuse across the separate train and calibration populations.
    if s.split != "train":
        raise ValueError("auxiliary fit requires train-only scenarios")
    return hashlib.sha256(repr((s.domain,s.budget,s._items)).encode()).hexdigest()


def _null_features(domain, candidates, history, pred):
    """Within-episode probability and relative-contrast features for null detection.

    Avoids raw level means that shift under global cue attenuation while
    retaining calibrated hit/opportunity summaries and public receipt ratios.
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
    hits = sum(1 for aid, hit in history if aid not in (STOP, WAIT) and hit)
    misses = sum(1 for aid, hit in history if aid not in (STOP, WAIT) and not hit)
    probes_taken = hits + misses
    vis = _probes(candidates)
    cue_vals = sorted((cue(domain, c) for c in vis), reverse=True)
    c1 = cue_vals[0] if cue_vals else 0.
    c_med = cue_vals[len(cue_vals) // 2] if cue_vals else 0.
    c_gap = c1 - c_med
    rel_gaps = []
    for axis in range(9):
        vals = sorted((c.features[axis] for c in vis), reverse=True)
        rel_gaps.append((vals[0] - vals[len(vals) // 2]) if vals else 0.)
    n_vis = len(vis) / 10.
    pending = float(any(c.action_id == WAIT for c in candidates))
    return (pred["stop_calibrated"], p1, p2, p_sum, p_any, g1, g2, g_sum,
            c1, c_gap, *rel_gaps, n_vis, pending,
            hits / (probes_taken + 1.), misses / (probes_taken + 1.),
            float(hits > 0), float(probes_taken == 0))


def _null_rows(scenarios, seed, base_models):
    """Train-only null-episode rows over the same off-policy rollouts."""
    buckets = {d: [] for d in DOMAINS}
    rng = random.Random(seed)
    for s in scenarios:
        if s.split != "train":
            raise ValueError("auxiliary label access is train-only")
        d = s.domain
        ep = s.new_episode(); history = []
        if ep._scenario.split != "train":
            raise ValueError("auxiliary oracle is train-only")
        y_null = int(ep._feasible(0, set()) == 0)
        while not ep.done:
            candidates = ep.observe()
            pred = base_models.predict(d, candidates, history)
            buckets[d].append((_null_features(d, candidates, history, pred), y_null))
            teacher = ep.oracle_action()
            choices = [c.action_id for c in candidates if c.action_id != STOP]
            action = rng.choice(choices) if choices and rng.random() < .35 else teacher
            result = ep.step(action)
            history.append((action, result.hit))
    return buckets


@dataclass(frozen=True)
class AuxiliaryModels:
    heads: dict

    def predict(self, domain, candidates, history):
        """Observation-only predictions, independent of scenario and labels."""
        if domain not in self.heads:
            raise ValueError("unknown domain")
        probes = _probes(candidates)
        result = {k:{} for k in ("plain_raw","plain_calibrated","graph_raw","graph_calibrated")}
        models = self.heads[domain]
        for c in probes:
            for k, features in (("plain",_plain_features(domain,c,history)),
                               ("graph",_graph_features(domain,c,probes,history))):
                p,q = models[k].scores(features)
                result[k+"_raw"][c.action_id] = p
                result[k+"_calibrated"][c.action_id] = q
        result["stop_raw"], result["stop_calibrated"] = models["stop"].scores(
            _stop_features(candidates,history))
        if "null" in models:
            result["null_raw"], result["null_calibrated"] = models["null"].scores(
                _null_features(domain, candidates, history, result))
        return result

    def to_dict(self):
        return {d:{name:model.to_dict() for name,model in hs.items()}
                for d,hs in self.heads.items()}


def fit_auxiliary(train_scenarios, calib_scenarios):
    train = tuple(train_scenarios); cal = tuple(calib_scenarios)
    ti = [_identity(s) for s in train]; ci = [_identity(s) for s in cal]
    if len(set(ti)) != len(ti) or len(set(ci)) != len(ci) or set(ti) & set(ci):
        raise ValueError("duplicate or overlapping auxiliary training/calibration scenarios")
    train_rows, train_counts = _training_rows(train, FIT_SEED)
    cal_rows, cal_counts = _training_rows(cal, FIT_SEED+1)
    heads = {}; results = {}
    for d in DOMAINS:
        heads[d] = {}; results[d] = {}
        for k in ("plain","graph","stop"):
            heads[d][k],results[d][k] = _fit_binary(train_rows[d][k],cal_rows[d][k])
    base_models = AuxiliaryModels(heads)
    null_train = _null_rows(train, FIT_SEED, base_models)
    null_cal = _null_rows(cal, FIT_SEED+1, base_models)
    for d in DOMAINS:
        heads[d]["null"], results[d]["null"] = _fit_binary(null_train[d], null_cal[d])
    models = AuxiliaryModels(heads)
    report = {"training_trajectories":train_counts,
              "calibration_trajectories":cal_counts,
              "fit_seed":FIT_SEED,
              "training_population_sha256":hashlib.sha256(json.dumps(ti).encode()).hexdigest(),
              "calibration_population_sha256":hashlib.sha256(json.dumps(ci).encode()).hexdigest(),
              "heads":results}
    return models,report
