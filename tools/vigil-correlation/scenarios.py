"""Synthetic, alert-only Vigil cross-domain evidence scenarios.

The task has one cutoff after T observation arrival slots. File and network
channels carry different abstract, normalized metadata measurements rather than
raw file contents, packets, addresses, users or paths. Events may be delayed or
unobserved. The same-actor edge represents verified synthetic attribution, not
proof that a file was transmitted or an actor was malicious. Benign jobs can
have the same edges and high activity. Scenario truth is private to generation;
labels describe support available by the cutoff, not hidden malicious intent.

Fixed six nodes per slot: file observation, network observation, two possible
actors, host, context. Relation channels are self, file-to-actor attribution,
network-to-actor attribution, device membership, and observed context; edges are
bidirectional within relation types (adj[dst,src]). Actor identities are assigned
at random per episode. Missing nodes have all-zero features and no edges.
"""
from __future__ import annotations

import numpy as np

CLASSES = ("routine", "file_only", "network_only", "independent", "linked", "uncertain")
PROFILES = (
    "complete", "missing_file", "missing_network", "intermittent",
    "missing_attribution", "delayed", "both_missing",
)
T, N, F, R = 10, 6, 16, 5
# Shared feature positions; their meaning after TIME is domain-specific except
# for observed maintenance/context, measurement quality and source-event age.
FILE, NET, ACTOR, HOST, CONTEXT, TIME, VOLUME, NOVELTY, DELTA, DIVERSITY, RECURRENCE, HINT, QUALITY, BASE, EXTRA, AGE = range(F)
ATTR_FILE, ATTR_NET = 1, 2
NODE_HOST, NODE_CONTEXT = 4, 5
# Frame score = broad observed change salience; the structural guard uses a
# conservative lower salience cutoff than the detector to admit candidates.
DEFAULT_THRESHOLDS = (1.02, 1.02)
MIN_COVERAGE = 7
MIN_ANOMALY = 2
LINK_LAG = 2
GUARD_SALIENCE = .52


def frame_score(x):
    """Observed score for the deterministic comparator; no hidden labels."""
    f = np.asarray(x)[..., :2, :]
    return (.44 * np.maximum(f[..., VOLUME], 0) + .75 * f[..., NOVELTY]
            + .29 * np.abs(f[..., DELTA]) + .36 * f[..., DIVERSITY]
            + .24 * f[..., EXTRA] - .47 * f[..., HINT])


def _actor_visibility(adj):
    """(B,T,domain,actor) Boolean observed typed attribution."""
    return np.stack([adj[:, :, ATTR_FILE, 0, 2:4],
                     adj[:, :, ATTR_NET, 1, 2:4]], axis=2) > 0


def _pair_masks(x, adj, eligible):
    """Visible nearby attributed pairs, split by same and different actors.

    Compare source-event timestamps rather than arrival order. A delayed event
    is present only if it arrived by cutoff. Each pair implies timing and
    observed attribution, never any transfer of bytes or causation.
    """
    actors = _actor_visibility(adj) & eligible[..., None]
    event_t = np.rint(x[..., :2, TIME] * (T - 1)).astype(np.int16)
    near = np.abs(event_t[:, :, 0, None] - event_t[:, None, :, 1]) <= LINK_LAG
    # The two actor slots are fixed. Match each slot directly to avoid
    # materializing a batch x T x T x actor tensor for each comparison.
    file_a, file_b = actors[:, :, 0, 0, None], actors[:, :, 0, 1, None]
    net_a, net_b = actors[:, None, :, 1, 0], actors[:, None, :, 1, 1]
    same = near & ((file_a & net_a) | (file_b & net_b))
    different = near & ((file_a & net_b) | (file_b & net_a))
    return same, different


def guard_from_observations(x, adj, present):
    # This gate deliberately admits high-activity benign jobs too. It affords
    # the model a candidate to assess, not an oracle-provided anomaly class.
    salient = (frame_score(x) >= GUARD_SALIENCE) & present[..., :2]
    same, _ = _pair_masks(x, adj, salient)
    return same.any(axis=(1, 2))


def generate(seed, n, profile="mixed", shift=False):
    """Return NumPy batches with independent latent and observation-level truth.

    y encodes the evidence-supported class at this cutoff. A missing or weakly
    observed channel leaves cross-domain resolution uncertain. The independent
    domains targets preserve visible single-domain information and domain_mask
    explicitly marks unknown labels. Evidence supervision marks only observed
    abnormal windows for known positives, benign high-activity observations for
    known negative controls, and observed actors/host/context as applicable.
    """
    if profile != "mixed" and profile not in PROFILES:
        raise ValueError(f"unknown profile {profile}")
    if n <= 0:
        raise ValueError("positive batch size required")
    rng = np.random.default_rng(seed)
    t = np.arange(T)[None, :, None]
    # No latent "uncertain" scenario; uncertainty is a consequence of evidence.
    latent = rng.choice(5, n, p=[.24, .18, .18, .20, .20]).astype(np.int64)
    anomaly = np.stack([np.isin(latent, [1, 3, 4]), np.isin(latent, [2, 3, 4])], axis=-1)
    starts = rng.integers(1, 7 if shift else 6, (n, 2))
    starts[:, 1] = np.where(latent == 4, np.clip(starts[:, 0] + rng.integers(-1, 3, n), 1, T - 2), starts[:, 1])
    lengths = rng.integers(2 if shift else 3, 6, (n, 2))
    # Linked anomalies can be adjacent rather than simultaneous.
    abnormal = anomaly[:, None, :] & (t >= starts[:, None, :]) & (t < starts[:, None, :] + lengths[:, None, :])

    # Benign maintenance/sync/build-like activity: some coincident, some
    # separated, independent of latent class. It can look anomalous by volume
    # or novelty and can carry verified attribution to one common actor.
    benign_pair = rng.random(n) < (.48 if shift else .38)
    benign_enabled = (rng.random((n, 2)) < (.40 if shift else .29)) | benign_pair[:, None]
    benign_starts = rng.integers(1, 8, (n, 2))
    benign_starts[:, 1] = np.where(benign_pair, np.clip(benign_starts[:, 0] + rng.integers(-1, 2, n), 1, T - 2), benign_starts[:, 1])
    benign_len = rng.integers(2, 6, (n, 2))
    benign = benign_enabled[:, None, :] & (t >= benign_starts[:, None, :]) & (t < benign_starts[:, None, :] + benign_len[:, None, :])

    # Simulate profile-relative normalized statistics (no raw identifying
    # content). File changes tend to be more irregular; network behavior has
    # a periodic component and persistent changes. Distinct channel-specific
    # event shapes overlap intentionally. Device profile and noise vary by
    # episode; held-out shift increases benign overlap and measurement noise.
    baseline = rng.uniform(.3, 1.2, (n, 2)).astype(np.float32)
    phase = rng.uniform(0, 2 * np.pi, (n, 2))
    cycle = np.sin(t * rng.uniform(.6, 1.6, (n, 1, 2)) + phase[:, None, :])
    noise = rng.normal(0, .28 if shift else .22, (n, T, 2, 5))
    modes = rng.integers(0, 3, (n, 2))  # volume, novelty, mixed
    scale = rng.uniform(.7 if shift else .85, 1.4, (n, 2))
    pulse = (abnormal * scale[:, None, :]).astype(np.float32)
    burst = benign * rng.uniform(.75, 1.6 if shift else 1.37, (n, 1, 2))
    volume = (.15 + cycle * np.array([.12, .30]) + noise[..., 0]
              + pulse * np.where(modes[:, None, :] == 1, .55, 1.75)
              + burst * 1.45)
    novelty = (.15 + noise[..., 1] * .37
               + pulse * np.where(modes[:, None, :] == 0, .10, .55)
               + burst * rng.uniform(.03, .30 if shift else .23, (n, 1, 2)))
    delta = (.10 + noise[..., 2]
             + pulse * np.where(modes[:, None, :] == 0, .75, .48)
             + burst * rng.uniform(.15, .80, (n, 1, 2)))
    diversity = (.15 + noise[..., 3] * .50
                 + pulse * np.where(modes[:, None, :] == 0, .18, .60)
                 + burst * .22)
    extra = (.18 + noise[..., 4] * .50 + .30 * pulse + .22 * burst)
    # Maintenance context is observable but incomplete and sometimes present
    # during genuinely unusual activity. It is not a privileged oracle.
    hint_p = np.where(benign, .72 if not shift else .62, .13)
    hint_p = np.where(abnormal, np.where(benign, .62, .25), hint_p)
    hint = (rng.random((n, T, 2)) < hint_p).astype(np.float32)
    quality = rng.uniform(.65 if shift else .78, 1., (n, T, 2))

    src = np.zeros((n, T, 2, F), np.float32)
    src[:, :, 0, FILE] = 1
    src[:, :, 1, NET] = 1
    src[..., TIME] = np.broadcast_to(t / (T - 1), (n, T, 2))
    src[..., VOLUME] = np.clip(volume, -1, 3.5)
    src[..., NOVELTY] = np.clip(novelty, 0, 1.5)
    src[..., DELTA] = np.clip(delta, -1, 2)
    src[..., DIVERSITY] = np.clip(diversity, 0, 1.5)
    src[..., HINT] = hint
    src[..., QUALITY] = quality
    src[..., BASE] = baseline[:, None, :]
    src[..., EXTRA] = np.clip(extra, 0, 1.5)
    # Source-specific known attribution. Ordinary activity can change actors
    # between windows. During abnormal independent episodes actors differ;
    # during linked episodes they match by construction, but a match alone
    # means only shared attribution. Benign co-occurrences also match.
    actor_seed = rng.integers(0, 2, n)
    actors = rng.integers(0, 2, (n, T, 2))
    a_anomaly = np.stack([actor_seed, np.where(latent == 3, 1 - actor_seed, actor_seed)], -1)
    a_benign = rng.integers(0, 2, (n, 2))
    a_benign[:, 1] = np.where(benign_pair, a_benign[:, 0], a_benign[:, 1])
    actors = np.where(benign, a_benign[:, None, :], actors)
    actors = np.where(abnormal, a_anomaly[:, None, :], actors)

    if profile == "mixed":
        kinds = rng.choice(len(PROFILES), n, p=[.36, .10, .10, .15, .12, .14, .03])
    else:
        kinds = np.full(n, PROFILES.index(profile), dtype=np.int64)
    visible = rng.random((n, T, 2)) >= (.04 if shift else .02)
    visible[kinds == PROFILES.index("complete")] = True
    visible[kinds == PROFILES.index("missing_file"), :, 0] = False
    visible[kinds == PROFILES.index("missing_network"), :, 1] = False
    visible[kinds == PROFILES.index("both_missing")] = False
    for i in np.flatnonzero(kinds == PROFILES.index("intermittent")):
        a = rng.integers(0, T - 3)
        c = rng.integers(0, 2)
        visible[i, a:a + rng.integers(3, 5), c] = False
        visible[i] &= rng.random((T, 2)) >= (.21 if shift else .12)
    attributed = rng.random((n, T, 2)) >= (.15 if shift else .07)
    # For missing-attribution profiles, either one or both channel identities
    # are unavailable for the whole episode; choose independently of outcome.
    for i in np.flatnonzero(kinds == PROFILES.index("missing_attribution")):
        c = rng.integers(0, 3)
        if c == 2:
            attributed[i] = False
        else:
            attributed[i, :, c] = False
    # Delay observations, respecting arrival cutoff. If more than one arrives
    # in a domain/slot, retain the latest source event. No access to future or
    # dropped rows is given to the model. Real collectors may keep richer queues.
    delay = np.zeros((n, T, 2), dtype=np.int16)
    for i in np.flatnonzero(kinds == PROFILES.index("delayed")):
        delay[i] = np.where(rng.random((T, 2)) < (.65 if shift else .55),
                            rng.integers(1, 5 if shift else 4, (T, 2)), 0)
    source = np.full((n, T, 2), -1, np.int16)
    for j in range(T):
        arr = j + delay[:, j, :]
        rows, channels = np.where(visible[:, j, :] & (arr < T))
        source[rows, arr[rows, channels], channels] = j
    present = np.zeros((n, T, N), bool)
    present[..., :2] = source >= 0
    x = np.zeros((n, T, N, F), np.float32)
    # Host/context always available but only reveal ordinary context and
    # coverage, never actual latent state. Context hint derived from noisy
    # observed source rows; no hidden maintenance indicator.
    present[..., NODE_HOST] = True
    present[..., NODE_CONTEXT] = True
    x[..., NODE_HOST, HOST] = 1
    x[..., NODE_CONTEXT, CONTEXT] = 1
    x[..., NODE_HOST, TIME] = np.arange(T) / (T - 1)
    x[..., NODE_CONTEXT, TIME] = np.arange(T) / (T - 1)
    x[..., NODE_HOST, QUALITY] = present[..., :2].mean(-1)
    adj = np.zeros((n, T, R, N, N), np.float32)
    received_abnormal = np.zeros((n, T, 2), bool)
    received_benign = np.zeros((n, T, 2), bool)
    for c in range(2):
        i, j = np.where(present[..., c])
        s = source[i, j, c]
        x[i, j, c] = src[i, s, c]
        x[i, j, c, AGE] = (j - s) / 4
        received_abnormal[i, j, c] = abnormal[i, s, c]
        received_benign[i, j, c] = benign[i, s, c]
        avail = attributed[i, s, c]
        ai, aj = i[avail], j[avail]
        an = actors[ai, s[avail], c] + 2
        present[ai, aj, an] = True
        x[ai, aj, an, ACTOR] = 1
        x[ai, aj, an, TIME] = aj / (T - 1)
        x[ai, aj, an, QUALITY] = 1
        # Only observed actor observations summarized from actual rows.
        x[ai, aj, an, VOLUME] += np.maximum(x[ai, aj, c, VOLUME], 0) * .35
        x[ai, aj, an, HINT] += x[ai, aj, c, HINT] * .5
        adj[ai, aj, c + 1, c, an] = 1
        adj[ai, aj, c + 1, an, c] = 1
    # Recurrence is derived from previously delivered observations only. The
    # input contains no preceding value that belonged to a dropped or late row.
    last_seen = np.zeros((n, 2), np.float32)
    for j in range(T):
        x[:, j, :2, RECURRENCE] = np.where(present[:, j, :2], last_seen, 0)
        last_seen = np.where(present[:, j, :2],
                             np.clip(x[:, j, :2, VOLUME] / 2.5, 0, 1.5), last_seen)
    x[..., NODE_CONTEXT, HINT] = x[..., :2, HINT].max(axis=-1)
    x[..., NODE_CONTEXT, QUALITY] = present[..., :2].mean(-1)
    # Host membership and contextual links reflect delivered observations.
    for k in range(4):
        has = present[..., k]
        adj[..., 3, k, NODE_HOST] = adj[..., 3, NODE_HOST, k] = has
    for c in range(2):
        has = present[..., c]
        adj[..., 4, c, NODE_CONTEXT] = adj[..., 4, NODE_CONTEXT, c] = has
    for k in range(N):
        adj[..., 0, k, k] = present[..., k]
    x *= present[..., None]

    observed_count = present[..., :2].sum(axis=1)
    observed_abnormal = received_abnormal.sum(axis=1)
    # Known negatives require good coverage. Known positives require at least
    # two delivered abnormal windows, even if other windows are absent. Label
    # masking keeps a known one-domain anomaly available to its own classifier.
    domain_mask = np.where(anomaly, observed_abnormal >= MIN_ANOMALY,
                           observed_count >= MIN_COVERAGE)
    domains = (anomaly & domain_mask).astype(np.float32)
    y = np.full(n, 5, np.int64)
    complete = domain_mask.all(axis=1)
    y[complete & ~anomaly.any(axis=1)] = 0
    y[complete & anomaly[:, 0] & ~anomaly[:, 1]] = 1
    y[complete & ~anomaly[:, 0] & anomaly[:, 1]] = 2
    link_guard = guard_from_observations(x, adj, present)
    same, different = _pair_masks(x, adj, received_abnormal)
    # Different actors remain evidentially distinct even when the anomalous
    # windows are not nearby. Require both anomaly windows' verified actor
    # identities. This is a supported separation, never proof of independence.
    vis = _actor_visibility(adj) & received_abnormal[..., None]
    different_any = (vis[:, :, 0, :].any(axis=1) & vis[:, :, 1, ::-1].any(axis=1)).any(axis=1)
    y[complete & (latent == 3) & (different.any(axis=(1, 2)) | different_any)] = 3
    y[complete & (latent == 4) & same.any(axis=(1, 2)) & link_guard] = 4

    evidence = np.zeros((n, T, N), np.float32)
    evidence[..., :2] = ((received_abnormal & domains[:, None, :].astype(bool)) |
                         (received_benign & (domain_mask & ~anomaly)[:, None, :]))
    # Mark attributed actors only if a supporting observed domain event points
    # to them. Context is relevant for observed benign controls with hints.
    for c in range(2):
        for a in range(2, 4):
            evidence[..., a] = np.maximum(evidence[..., a], evidence[..., c] * (adj[..., c + 1, c, a] > 0))
    evidence[..., NODE_CONTEXT] = ((evidence[..., :2] > 0) & (x[..., :2, HINT] > 0)).any(axis=-1)
    evidence *= present

    return dict(x=x, adj=adj, present=present, y=y, domains=domains,
                domain_mask=domain_mask.astype(bool), evidence=evidence,
                guard=link_guard.astype(bool), latent=latent)


def deterministic_scores(data, thresholds=None):
    """A transparent observed-data comparator, not a generator-label oracle.

    Infer sustained salience from the second-highest observed value per source;
    a truly quiet classification requires sufficient observed windows. For two
    suspected anomalies, compare attributed salient observations by event time.
    Distinct actors outside a short timing window remain a supported separation.
    Output six log-like scores; the winning margin is confidence-oriented, not
    a probability. Tunable file and network thresholds default to (1.02,1.02).
    """
    thresholds = np.asarray(DEFAULT_THRESHOLDS if thresholds is None else thresholds, np.float32)
    if thresholds.shape != (2,) or not np.isfinite(thresholds).all() or (thresholds <= 0).any():
        raise ValueError("two positive file/network salience thresholds required")
    x, adj, present = data["x"], data["adj"], data["present"]
    known_rows = present[..., :2]
    fs = frame_score(x)
    fs = np.where(known_rows, fs, -100.)
    second = np.sort(fs, axis=1)[:, -2, :]
    marked = second >= thresholds
    known = (known_rows.sum(axis=1) >= MIN_COVERAGE) | marked
    full = known.all(axis=1)
    result = np.full(len(x), 5, np.int64)
    result[full & ~marked.any(axis=1)] = 0
    result[full & marked[:, 0] & ~marked[:, 1]] = 1
    result[full & ~marked[:, 0] & marked[:, 1]] = 2
    hot = (fs >= thresholds * .84) & known_rows
    same, diff = _pair_masks(x, adj, hot)
    attrs = _actor_visibility(adj) & hot[..., None]
    unequal = (attrs[:, :, 0, :].any(axis=1) & attrs[:, :, 1, ::-1].any(axis=1)).any(axis=1)
    same_evidence = same.any(axis=(1, 2))
    diff_evidence = diff.any(axis=(1, 2)) | unequal
    dual = full & marked.all(axis=1)
    result[dual & diff_evidence & ~same_evidence] = 3
    result[dual & same_evidence & guard_from_observations(x, adj, present)] = 4
    # Stable winner margin varies with the observed signal, permitting a
    # calibration cohort to choose an additional linked-confidence threshold.
    margins = np.clip(np.abs(second - thresholds), .05, 2.0)
    confidence = np.min(margins, axis=1)
    confidence = np.where(result == 4, confidence + .1 * np.minimum(3, same.sum(axis=(1, 2))), confidence)
    out = np.zeros((len(x), len(CLASSES)), np.float32)
    out[np.arange(len(x)), result] = 1 + confidence
    return out


def _check_pair_masks():
    # Exhaust all actor subsets, including missing and ambiguous attribution.
    # Reverse the arrival order and check both sides of the source-time cutoff.
    x = np.zeros((16, T, N, F), np.float32)
    adj = np.zeros((16, T, R, N, N), np.float32)
    eligible = np.zeros((16, T, 2), bool)
    eligible[:, -1, 0] = eligible[:, 0, 1] = True
    for i in range(16):
        adj[i, -1, ATTR_FILE, 0, 2:4] = [bool(i & 1), bool(i & 2)]
        adj[i, 0, ATTR_NET, 1, 2:4] = [bool(i & 4), bool(i & 8)]
    x[:, -1, 0, TIME] = LINK_LAG / (T - 1)
    same, different = _pair_masks(x, adj, eligible)
    for i in range(16):
        left, right = i & 3, i >> 2
        assert same[i, -1, 0] == bool(left & right)
        assert different[i, -1, 0] == bool(left & ((right >> 1) | (right << 1)))
    x[:, -1, 0, TIME] = (LINK_LAG + 1) / (T - 1)
    assert not any(mask.any() for mask in _pair_masks(x, adj, eligible))
    x[:, -1, 0, TIME] = 0
    eligible[:, 0, 1] = False
    assert not any(mask.any() for mask in _pair_masks(x, adj, eligible))


def _check():
    _check_pair_masks()
    for shift in (False, True):
        for p in (*PROFILES, "mixed"):
            d = generate(1024, 333, p, shift=shift)
            assert d["x"].shape == (333, T, N, F)
            assert d["adj"].shape == (333, T, R, N, N)
            assert d["present"].shape == (333, T, N)
            assert all(np.isfinite(v).all() for v in d.values())
            assert set(np.unique(d["y"])) <= set(range(len(CLASSES)))
            assert not np.any(d["x"][~d["present"]])
            assert not np.any(d["evidence"][~d["present"]])
            assert not np.any(d["adj"] * (~d["present"])[:, :, None, :, None])
            assert not np.any(d["adj"] * (~d["present"])[:, :, None, None, :])
            assert not np.any((d["y"] == 4) & ~d["guard"])
            assert not np.any(d["domains"] * ~d["domain_mask"])
            assert not np.any(d["x"][..., :2, TIME] > (np.arange(T)[None, :, None] / (T - 1) + 1e-6))
            if p == "complete":
                assert d["present"][..., :2].all()
            prev = np.zeros((333, 2), np.float32)
            for j in range(T):
                assert np.allclose(d["x"][:, j, :2, RECURRENCE], np.where(d["present"][:, j, :2], prev, 0))
                prev = np.where(d["present"][:, j, :2], np.clip(d["x"][:, j, :2, VOLUME] / 2.5, 0, 1.5), prev)
            if p in ("missing_file", "missing_network", "both_missing"):
                assert not d["guard"].any()
                assert (d["y"] == 5).all()
            score = deterministic_scores(d)
            stripped = {k: d[k] for k in ("x", "adj", "present")}
            assert np.array_equal(score, deterministic_scores(stripped))
            assert not np.any((score.argmax(-1) == 4) & ~d["guard"])
    print("scenario smoke checks passed")


if __name__ == "__main__":
    _check()
