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
