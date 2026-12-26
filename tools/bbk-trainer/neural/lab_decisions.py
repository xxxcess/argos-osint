"""Public-only cue ranking and the common independent STOP/WAIT policy.

The guarded gate is the qualified simulation arm from PR #226. It is
intentionally independent of the neural ranker being tested.
"""
from labs_scenarios import STOP, WAIT

STOP_OPPORTUNITY = .30
GUARD_MAX_HIT = .10
FIXED_WAIT_CUE = .54


def cue(domain, candidate, *, adaptive=False):
    s, d, link, breadth, novelty, persist, quality, attr, recent, good, bad, *_ = candidate.features
    if domain == "kingdoms":
        score = .10*s+.18*d+.20*link+.07*breadth+.13*novelty+.15*persist+.05*quality+.12*attr
    else:
        score = .08*s+.15*d+.20*link+.08*breadth+.09*novelty+.17*persist+.06*quality+.11*attr+.06*recent
    return score + (.16*good-.14*bad if adaptive else 0.)


def argmax(scores):
    if not scores:
        raise ValueError("empty ranking")
    return max(scores, key=lambda a: (scores[a], -a))


def shared_gate(domain, candidates, history, auxiliary=None, *, fixed_work=False, pred=None):
    """Return STOP/WAIT or None: the ranker may choose only legal probes.

    Fixed-work disables early STOP; both versions use same pending-arrival
    WAIT rule. No access to the tested ranker's outputs or private labels.
    """
    probes = {c.action_id:c for c in candidates if c.action_id not in (STOP, WAIT)}
    pending = any(c.action_id == WAIT for c in candidates)
    if not probes:
        return WAIT if pending else STOP
    if pending:
        return WAIT if max(cue(domain, c) for c in probes.values()) < FIXED_WAIT_CUE else None
    if fixed_work:
        return None
    if pred is None:
        if auxiliary is None:
            raise ValueError("guarded gate requires independent calibrated auxiliary")
        pred = auxiliary.predict(domain, candidates, history)
    probs = pred["plain_calibrated"]
    if set(probs) != set(probes):
        raise ValueError("candidate score support differs from legal probes")
    if pred["stop_calibrated"] < STOP_OPPORTUNITY and max(probs.values()) < GUARD_MAX_HIT:
        return STOP
    return None


# Calibration-selected null-aware stopping thresholds (fitted strictly on
# train + calibration; never tuned on held-out fresh or shifted panels).
NULL_STEP0_PROB = .85
NULL_STEP0_MAX_HIT = .40
NULL_POST_PROB = .65
NULL_POST_MAX_HIT = .16
ACTIVE_STOP_OPPORTUNITY = .18
ACTIVE_GUARD_MAX_HIT = .08


def null_aware_gate(domain, candidates, history, auxiliary=None, *, pred=None):
    """Independent null-aware STOP/WAIT gate preserving the shared WAIT rule.

    Uses only public candidate observations, history receipts, and independent
    auxiliary predictions (plain/graph/stop/null) without seeing ranker outputs.
    """
    probes = {c.action_id: c for c in candidates if c.action_id not in (STOP, WAIT)}
    pending = any(c.action_id == WAIT for c in candidates)
    if not probes:
        return WAIT if pending else STOP
    if pending:
        return WAIT if max(cue(domain, c) for c in probes.values()) < FIXED_WAIT_CUE else None
    if pred is None:
        if auxiliary is None:
            raise ValueError("null-aware gate requires independent calibrated auxiliary")
        pred = auxiliary.predict(domain, candidates, history)
    probs = pred["plain_calibrated"]
    gprobs = pred["graph_calibrated"]
    if set(probs) != set(probes) or set(gprobs) != set(probes):
        raise ValueError("candidate score support differs from legal probes")
    max_both = max(max(probs.values()), max(gprobs.values()))
    hits = sum(1 for aid, hit in history if aid not in (STOP, WAIT) and hit)
    probes_taken = sum(1 for aid, _ in history if aid not in (STOP, WAIT))
    p_null = pred.get("null_calibrated", 0.)
    if probes_taken == 0:
        if p_null >= NULL_STEP0_PROB and max_both < NULL_STEP0_MAX_HIT:
            return STOP
        return None
    if hits == 0:
        if ((p_null >= NULL_POST_PROB and max_both < NULL_POST_MAX_HIT)
                or (pred["stop_calibrated"] < STOP_OPPORTUNITY and max_both < GUARD_MAX_HIT)):
            return STOP
        return None
    if pred["stop_calibrated"] < ACTIVE_STOP_OPPORTUNITY and max_both < ACTIVE_GUARD_MAX_HIT:
        return STOP
    return None
