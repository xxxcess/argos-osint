"""Offline synthetic aggregate-observation labs for shared discovery research.

Kingdoms models candidate local checks of a static table, including strata,
field associations and data quality. Infil models candidate inspections of
buffered defensive file/network activity summaries released over time. These
are synthetic abstract observations, not production data, a security verdict,
or instructions for interacting with a real device/network.

The policy interface exposes normalized observable cues and verified probe
feedback only. Truth is retained by the episode scorer; the supervised oracle
is explicitly unavailable on held-out episodes. All comparisons can construct
fresh independent episodes from the same immutable scenario.
"""

from dataclasses import dataclass
import hashlib
import math
import random


DOMAINS = ("kingdoms", "infil")
FAMILIES = {
    "kingdoms": ("clustered", "sparse", "relationships", "missingness",
                 "confounded", "null"),
    "infil": ("correlated", "drift", "burst_confounded", "delayed",
              "partial_attribution", "null"),
}
FEATURE_NAMES = (
    "signal",             # Observable magnitude of a candidate change.
    "deviation",          # Residual against a robust baseline.
    "relationship",       # Observable co-occurrence, not inferred causation.
    "breadth",            # Fraction of samples/windows supporting the cue.
    "novelty",            # Difference from familiar partitions/event summaries.
    "persistence",        # Consistency across strata or time windows.
    "quality",            # Observable completeness / validity of summary.
    "attribution",        # Strength of available key/entity attribution.
    "recency",            # Static midpoint; decay after streaming release.
    "related_hits",       # Proportion of verified positive checks in this group.
    "related_misses",     # Proportion of verified negative checks in this group.
    "budget_left",        # Fraction of non-stop action slots remaining.
    "stream_progress",    # Fraction of observation clock elapsed.
    "pending_arrivals",   # Public buffered window count fraction (no content).
    "wait",               # Candidate advances the stream without a probe.
    "stop",               # Candidate closes the episode without further work.
)
FEATURE_DIM = len(FEATURE_NAMES)
STOP = -1
WAIT = 10
POLICIES = ("systematic", "domain_cues", "adaptive")
DEFAULT_SEED = 20261225
SPLITS = ("train", "heldout")
KINDS = {
    "kingdoms": ("distribution", "stratum", "field_association", "missingness",
                 "entity_link"),
    "infil": ("file_history", "network_baseline", "entity_correlation",
              "activity_window", "attribution"),
}

# The first eight observable cues have overlapping noisy distributions. The
# generator chooses latent relevant evidence BEFORE sampling these summaries.
# Each family has multiple observable explanations, including high-amplitude
# non-hits. No threshold or feature is a hidden hit indicator.
_TARGET_PROFILES = {
    "clustered":           (.74, .69, .66, .76, .51, .72, .76, .65),
    "sparse":              (.55, .74, .51, .23, .82, .52, .80, .71),
    "relationships":       (.45, .52, .85, .61, .63, .66, .73, .80),
    "missingness":         (.55, .62, .55, .63, .67, .71, .32, .73),
    "confounded":          (.64, .55, .69, .51, .58, .73, .76, .70),
    "correlated":          (.61, .69, .83, .58, .62, .72, .75, .78),
    "drift":               (.47, .68, .52, .77, .44, .89, .74, .69),
    "burst_confounded":    (.69, .73, .68, .56, .68, .57, .72, .76),
    "delayed":             (.55, .65, .72, .49, .66, .72, .67, .77),
    "partial_attribution": (.65, .68, .77, .48, .69, .66, .60, .39),
}
_BACKGROUND = (.38, .35, .36, .51, .36, .47, .73, .66)
_CONFOUNDERS = (
    # High isolated amplitude, high apparent novelty or weak corroboration.
    (.83, .77, .29, .43, .68, .30, .65, .52),
    (.47, .48, .75, .70, .68, .45, .42, .37),
    (.53, .59, .47, .71, .77, .63, .38, .56),
    (.59, .58, .62, .68, .43, .70, .74, .61),
)


def _clip(x):
    return min(1.0, max(0.0, x))


def _seed(domain, split, family, index, seed):
    # Stable across Python processes; independent split and domain namespaces.
    message = f"fleetworks-two-labs-v1|{domain}|{split}|{family}|{index}|{seed}"
    return int.from_bytes(hashlib.sha256(message.encode("utf-8")).digest()[:8], "big")


@dataclass(frozen=True)
class Candidate:
    """Public policy input only; does not include split, family or truth."""

    action_id: int
    features: tuple[float, ...]
    group: int
    cost: int = 1
    kind: str = "probe"


@dataclass(frozen=True)
class Outcome:
    """A selected local check receipt, with truth of that check alone."""

    action_id: int
    hit: bool
    work: int
    stopped: bool


@dataclass(frozen=True)
class _Item:
    """Private scorer state; never returned from observe()."""

    action_id: int
    group: int
    kind: str
    arrival: int
    cues: tuple[float, ...]
    target: bool


@dataclass(frozen=True)
class Scenario:
    domain: str
    split: str
    scenario_id: str
    family: str
    budget: int
    _items: tuple[_Item, ...]

    def new_episode(self):
        return Episode(self)


def _make_scenario(domain, split, family, index, seed):
    rng = random.Random(_seed(domain, split, family, index, seed))
    heldout = split == "heldout"
    count = rng.randint(8, 10)
    budget = rng.choice((4, 5, 6))
    groups = [rng.randrange(4) for _ in range(count)]
    # Ensure every group in this scenario has at least one member while
    # preserving randomized order; clustered hits can share a group.
    for g in range(4):
        groups[g] = g
    rng.shuffle(groups)
    kinds = [rng.choice(KINDS[domain]) for _ in range(count)]
    arrivals = [0] * count
    if domain == "infil":
        # A public buffered queue releases summaries in subsequent windows.
        # The count/release clock is visible, contents/labels are not.
        delayed = rng.sample(range(count), rng.randint(2, min(4, count - 4)))
        for i in delayed:
            arrivals[i] = rng.randint(1, 3 if not heldout else 4)
        if family == "delayed" and not any(arrivals[i] >= 2 for i in delayed):
            arrivals[delayed[0]] = 2

    n_targets = 0 if family == "null" else (
        rng.choice((1, 2)) if family == "sparse" else rng.choice((2, 3, 4))
    )
    pool = list(range(count))
    target_ids = set()
    if family in ("clustered", "correlated", "relationships"):
        possible = [g for g in range(4) if groups.count(g) >= 2]
        cluster = rng.choice(possible)
        cluster_ids = [i for i in pool if groups[i] == cluster]
        selected = rng.sample(cluster_ids, min(len(cluster_ids), n_targets))
        target_ids.update(selected)
    if family == "delayed":
        late = [i for i in pool if arrivals[i] >= 2]
        chosen = rng.choice(late)
        arrivals[chosen] = min(arrivals[chosen], budget - 1)
        target_ids.add(chosen)
    target_ids.update(rng.sample([i for i in pool if i not in target_ids],
                                 n_targets - len(target_ids)))

    # More and noisier confounders on held-out observations. All target labels
    # are latent scenario truth; the noisy inputs below are observations.
    negatives = [i for i in pool if i not in target_ids]
    confounder_n = min(len(negatives), rng.randint(2, 4) + int(heldout))
    if family in ("null", "confounded", "burst_confounded"):
        confounder_n = min(len(negatives), confounder_n + 1)
    confounders = set(rng.sample(negatives, confounder_n))
    samples = []
    for i in pool:
        if i in target_ids:
            profile = _TARGET_PROFILES[family]
        elif i in confounders:
            profile = rng.choice(_CONFOUNDERS)
        else:
            profile = _BACKGROUND
        # Family-level nuisance shifts are not passed to a scorer. Held-out
        # observations also have slightly greater measurement variation.
        noise = .13 if not heldout else .17
        shift = rng.uniform(-.055, .055)
        cues = tuple(float(_clip(rng.gauss(mean + shift, noise))) for mean in profile)
        samples.append(_Item(i, groups[i], kinds[i], arrivals[i], cues,
                             i in target_ids))
    scenario_id = f"{domain}-{split}-{family}-{index:04d}"
    return Scenario(domain, split, scenario_id, family, budget, tuple(samples))


def generate_scenarios(domain, split, per_family=24, seed=DEFAULT_SEED):
    """Independent deterministic train/held-out population with fixed families."""
    if domain not in DOMAINS or split not in SPLITS:
        raise ValueError("invalid lab domain or split")
    if not isinstance(per_family, int) or not 1 <= per_family <= 1024:
        raise ValueError("per_family outside bounded range 1..1024")
    return tuple(_make_scenario(domain, split, family, i, seed)
                 for family in FAMILIES[domain] for i in range(per_family))


class Episode:
    """Replayable environment. Model sees only observe() and its own receipts."""

    def __init__(self, scenario):
        self._scenario = scenario
        self._checked = {}
        self._history = []
        self.turn = 0
        self.stopped = False

    @property
    def actions(self):
        return self.turn

    @property
    def steps(self):
        return self.turn

    @property
    def done(self):
        return self.stopped or self.turn >= self._scenario.budget

    @property
    def history(self):
        return tuple(self._history)

    def _pending_count(self):
        return sum(item.arrival > self.turn for item in self._scenario._items)

    def _feedback(self, group):
        results = [result for i, result in self._checked.items()
                   if group < 0 or self._scenario._items[i].group == group]
        # Fractions are bounded, with a prior pseudo-count so one check isn't
        # a claim of perfect certainty; retain confirmed negative evidence.
        n = len(results) + 1
        return sum(results) / n, (len(results) - sum(results)) / n

    def _context(self):
        budget = self._scenario.budget
        return ((budget - self.turn) / budget,
                self.turn / budget,
                self._pending_count() / len(self._scenario._items))

    def observe(self):
        if self.done:
            return ()
        context = self._context()
        candidates = []
        for item in self._scenario._items:
            if item.action_id in self._checked or item.arrival > self.turn:
                continue
            recency = (.5 if self._scenario.domain == "kingdoms" else
                       math.exp(-.30 * (self.turn - item.arrival)))
            feedback = self._feedback(item.group)
            features = (*item.cues, recency, *feedback, *context, 0., 0.)
            candidates.append(Candidate(item.action_id, features, item.group,
                                        kind=item.kind))
        # The stop/wait candidates see a public summary of currently accessible
        # cues, not pending content or any unverified outcome. The mean of the
        # strongest two cues per axis avoids one unrelated extreme dominating.
        summary = []
        for axis in range(9):
            values = sorted((c.features[axis] for c in candidates), reverse=True)[:2]
            summary.append(sum(values) / len(values) if values else 0.)
        feedback = self._feedback(-1)
        special = (*summary, *feedback, *context)
        if self._scenario.domain == "infil" and self._pending_count():
            candidates.append(Candidate(WAIT, (*special, 1., 0.), -1, kind="wait"))
        candidates.append(Candidate(STOP, (*special, 0., 1.), -1, cost=0,
                                    kind="stop"))
        return tuple(candidates)

    def step(self, action_id):
        if self.done:
            raise ValueError("episode already complete")
        if action_id not in {c.action_id for c in self.observe()}:
            raise ValueError("action not in public observation")
        if action_id == STOP:
            self.stopped = True
            outcome = Outcome(STOP, False, 0, True)
        elif action_id == WAIT:
            self.turn += 1
            outcome = Outcome(WAIT, False, 1, False)
        else:
            item = self._scenario._items[action_id]
            self._checked[action_id] = item.target
            self.turn += 1
            outcome = Outcome(action_id, item.target, 1, False)
        self._history.append(outcome)
        return outcome

    def oracle_action(self):
        """Supervised teacher uses current labels, training split ONLY."""
        if self._scenario.split != "train":
            raise ValueError("oracle is train-only")
        if self.done:
            raise ValueError("episode already complete")
        visible = self.observe()
        hits = [c for c in visible if c.action_id >= 0 and c.action_id != WAIT
                and self._scenario._items[c.action_id].target]
        if hits:
            return max(hits, key=lambda c: (self._cue_score(c, adaptive=True),
                                            -c.action_id)).action_id
        # Do not label STOP merely because no current hit is visible. The
        # offline teacher can wait for a relevant buffered window that arrives
        # within the remaining action horizon, unlike the deployed policy.
        if any(c.action_id == WAIT for c in visible) and any(
                item.target and item.action_id not in self._checked
                and self.turn < item.arrival < self._scenario.budget
                for item in self._scenario._items):
            return WAIT
        return STOP

    def _cue_score(self, candidate, adaptive):
        s, d, link, breadth, novelty, persist, quality, attr, recent, good, bad, *_ = (
            candidate.features
        )
        # Public engineering control, not an oracle or calibrated probability.
        # Joint evidence is preferred over isolated change amplitude; quality
        # limitations are never themselves interpreted as a positive verdict.
        if self._scenario.domain == "kingdoms":
            score = (.10 * s + .18 * d + .20 * link + .07 * breadth
                     + .13 * novelty + .15 * persist + .05 * quality
                     + .12 * attr)
        else:
            score = (.08 * s + .15 * d + .20 * link + .08 * breadth
                     + .09 * novelty + .17 * persist + .06 * quality
                     + .11 * attr + .06 * recent)
        if adaptive:
            score += .16 * good - .14 * bad
        return score

    def control_action(self, policy="systematic"):
        if policy not in POLICIES:
            raise ValueError("unknown control")
        candidates = self.observe()
        if not candidates:
            raise ValueError("episode already complete")
        probes = [c for c in candidates if 0 <= c.action_id < WAIT]
        wait_available = any(c.action_id == WAIT for c in candidates)
        if policy == "systematic":
            if probes:
                return min(c.action_id for c in probes)
            return WAIT if wait_available else STOP
        adaptive = policy == "adaptive"
        if probes:
            ranked = sorted(probes, key=lambda c: (-self._cue_score(c, adaptive),
                                                    c.action_id))
            # Fixed thresholds, never tuned on held-out truth. Await a new
            # summary if current evidence is weak but the buffer is nonempty.
            if self._cue_score(ranked[0], adaptive) >= .54:
                return ranked[0].action_id
        return WAIT if wait_available else STOP

    def _feasible(self, turn=0, checked=()):
        # Exact optimistic number of target checks reachable under the public
        # release/action clock; audit metric only, never a policy input.
        remaining = sorted(item.arrival for item in self._scenario._items
                           if item.target and item.action_id not in checked)
        found = 0
        for arrival in remaining:
            turn = max(turn, arrival)
            if turn >= self._scenario.budget:
                break
            found += 1
            turn += 1
        return found

    def metrics(self):
        if not self.done:
            raise ValueError("truth-bearing evaluation only after episode ends")
        total = sum(item.target for item in self._scenario._items)
        hits = sum(self._checked.values())
        probes = len(self._checked)
        first = next((i + 1 for i, receipt in enumerate(self._history)
                      if receipt.hit), None)
        return {
            "target_total": total,
            "feasible_targets": self._feasible(),
            "hits": hits,
            "actions": self.turn,
            "probes": probes,
            "false_probes": probes - hits,
            "waits": sum(r.action_id == WAIT for r in self._history),
            "stopped": self.stopped,
            "work": sum(r.work for r in self._history),
            "first_hit_action": first,
            "false_stop": bool(self.stopped and self._feasible(self.turn, self._checked)),
            "correct_null": bool(total == 0 and self.stopped),
            "null_no_probe": bool(total == 0 and probes == 0 and self.stopped),
            "remaining_budget": self._scenario.budget - self.turn,
            "recall": hits / total if total else None,
            "feasible_recall": hits / self._feasible() if self._feasible() else None,
        }
