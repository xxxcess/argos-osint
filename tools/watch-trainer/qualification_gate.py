"""Calibration-only separate WAIT/ranking gate, for offline matched policy comparisons."""
import numpy as np
from network import probabilities
from scenarios import ACTIONS

WAIT = ACTIONS.index("wait")
KINDS = ("file", "interface", "socket", "request", "gap", "lookup", "removed")
GRID = np.arange(1, 100) / 100
# Fixed calibration safety margins, independent of all test outcomes.
MISS_CEILING = .045
UNNECESSARY_CEILING = .018


def non_wait_scores(logits, masks):
    probs = probabilities(logits, masks)
    scores = 1 - probs[:, WAIT]
    ranked = np.where(masks, logits, -np.inf).copy()
    ranked[:, WAIT] = -np.inf
    return scores, ranked.argmax(axis=1)


def predict_gate(logits, masks, kinds, thresholds, *, gate_scores=None):
    score, rank = non_wait_scores(logits, masks)
    if gate_scores is not None:
        score = checked_gate_scores(gate_scores, len(rank))
    t = np.array([thresholds[k] for k in kinds])
    return np.where((masks.sum(axis=1) > 1) & (score >= t), rank, WAIT)


def checked_gate_scores(scores, count):
    scores = np.asarray(scores)
    if scores.shape != (count,) or not np.all(np.isfinite(scores)) or np.any((scores < 0) | (scores > 1)):
        raise ValueError("invalid independent gate scores")
    return scores


def calibrate_gate(panels):
    """Fit kind thresholds against *entire* calibration panels.

    Each panel is a tuple (logits, mask, accepted-action bool matrix, kinds),
    with optional independent gate scores appended.
    Exclude singleton rows from conditional rate denominators. Ambiguous
    preferences require any accepted action and contribute an explicit error.
    The fixed thresholds are selected by minimizing max normalized safety
    violation across panels, then maximum normalized rate, mean error and deferral.
    """
    n = len(panels)
    denom = np.zeros((n, 3), dtype=int)
    # [kind, threshold, panel, (miss, unneeded, wrong/ambiguous, error)]
    counts = np.zeros((len(KINDS),len(GRID),n,4),dtype=int)
    for pi,panel in enumerate(panels):
        logits,masks,accepted,kinds = panel[:4]
        if not np.all(np.isin(kinds, KINDS)) or not np.all(masks[:, WAIT]):
            raise ValueError("invalid kinds or WAIT eligibility")
        if not np.all(np.any(accepted,axis=1)) or np.any(accepted & ~masks):
            raise ValueError("invalid calibration preferences")
        multi = masks.sum(axis=1)>1
        single = accepted.sum(axis=1)==1
        miss_group = multi & single & ~accepted[:,WAIT]
        unnecessary_group = multi & single & accepted[:,WAIT]
        denom[pi] = [miss_group.sum(),unnecessary_group.sum(),multi.sum()]
        score,rank = non_wait_scores(logits,masks)
        if len(panel) == 5:
            score = checked_gate_scores(panel[4], len(rank))
        elif len(panel) != 4:
            raise ValueError("invalid calibration panel")
        for ki,kind in enumerate(KINDS):
            g=(kinds==kind)&multi
            if not np.any(g):
                continue
            # Each row either uses its fixed eligible rank or waits. Gather
            # accepted outcomes once, then compare all cutoffs together.
            rows = np.flatnonzero(g)
            act = score[rows, None] >= GRID
            incorrect = ~np.where(act, accepted[rows, rank[rows], None],
                                  accepted[rows, WAIT, None])
            misses = ~act & miss_group[rows, None]
            unnecessary = act & unnecessary_group[rows, None]
            counts[ki, :, pi] = np.stack([
                misses.sum(axis=0), unnecessary.sum(axis=0),
                (incorrect & ~misses & ~unnecessary).sum(axis=0), incorrect.sum(axis=0)
            ], axis=1)
    if np.any(denom<=0):
        raise ValueError("calibration panels require both WAIT and non-WAIT controls")

    def objectives(totals, index_sums):
        # Axis 0 enumerates trials, axis 1 calibration panels. Retain the
        # original lexicographic order, including the deferral tie-break.
        load = np.maximum(totals[:, :, 0] / denom[:, 0] / MISS_CEILING,
                          totals[:, :, 1] / denom[:, 1] / UNNECESSARY_CEILING).max(axis=1)
        error = (totals[:, :, 3] / denom[:, 2]).mean(axis=1)
        deferral = (totals[:, :, 1] / denom[:, 1]).mean(axis=1)
        return list(zip(np.maximum(0., load - 1.).tolist(), load.tolist(),
                        error.tolist(), deferral.tolist(), (-index_sums).tolist(), strict=True))

    kinds_idx = np.arange(len(KINDS))
    grid_idx = np.arange(len(GRID))
    finalists = []
    for start in (24, 49, 74, 94):
        idx = np.full(len(KINDS), start)
        for _ in range(8):
            before = idx.copy()
            for k in kinds_idx:
                # Sweep one coordinate at a time. Other kinds' integer counts
                # are fixed across the grid, but change after each winner.
                other = counts[kinds_idx, idx].sum(axis=0) - counts[k, idx[k]]
                options = objectives(other + counts[k], idx.sum() - idx[k] + grid_idx)
                idx[k] = min(range(len(GRID)), key=options.__getitem__)
            if np.array_equal(idx, before):
                break
        # The final coordinate was swept with all other winners in place.
        finalists.append((options[idx[-1]], tuple(idx.tolist())))
    objective_value,idx=min(finalists)
    totals=counts[np.arange(len(KINDS)),np.array(idx)].sum(axis=0)
    return dict(thresholds=dict(zip(KINDS,GRID[list(idx)].tolist(),strict=True)),
                calibration_controls=denom.tolist(),calibration_errors=totals.tolist(),
                feasible=objective_value[0]==0, normalized_violation=objective_value[0],
                max_normalized_rate=objective_value[1], mean_error=objective_value[2])
