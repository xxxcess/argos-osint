"""Graph-conditioned information gain and one-step opportunity forecasts.

Offline research only. Fits on labeled synthetic TRAIN scenarios, then scores
public observations and calibrated marginal probabilities. The graph model is
a conservative, pairwise approximation: group-linked peers can inform one
another, using the excess label correlation estimated over non-linked pairs.
Expected graph information gain is a sum of marginal entropy reductions, not
joint entropy and not evidence that a probe target has been verified.

Both WAIT and probe actions advance the public arrival clock. A learned
probability of at least one relevant next-window arrival contributes to the
next-decision opportunity proxy for *both* actions. Waiting does not verify
a hidden target or provide direct label information.
"""

from collections import defaultdict
import math

from labs_scenarios import DOMAINS, STOP, WAIT


EPS = 1e-12
SMOOTHING = 4.0


def entropy(p):
    """Bernoulli entropy in bits, including exact endpoints."""
    if not math.isfinite(p) or not 0.0 <= p <= 1.0:
        raise ValueError("probability outside [0,1]")
    if p in (0.0, 1.0):
        return 0.0
    return -p * math.log2(p) - (1.0 - p) * math.log2(1.0 - p)


def conditional_peer(p, q, correlation):
    """Conditional peer marginals preserving the public prior marginals.

    Construct a feasible 2x2 joint from the two marginals and an empirical
    dependence estimate; clip to the Frechet bounds. Returns the peer
    posterior given a positive and negative observed result, respectively.
    """
    # Validate inputs without rounding or silently admitting NaN.
    entropy(p)
    entropy(q)
    if not math.isfinite(correlation) or abs(correlation) > 1.0:
        raise ValueError("invalid dependence estimate")
    if p <= EPS or p >= 1.0 - EPS:
        return q, q
    joint = p * q + correlation * math.sqrt(p * (1.0 - p) * q * (1.0 - q))
    joint = max(max(0.0, p + q - 1.0), min(min(p, q), joint))
    positive = max(0.0, min(1.0, joint / p))
    negative = max(0.0, min(1.0, (q - joint) / (1.0 - p)))
    return positive, negative


def peer_gain(p, q, correlation):
    positive, negative = conditional_peer(p, q, correlation)
    # Concavity implies nonnegative gain; clamp roundoff.
    return max(0.0, entropy(q) - p * entropy(positive) -
               (1.0 - p) * entropy(negative))


def _phi(counts):
    """Smoothed Pearson correlation of binary label pairs."""
    a, b, c, d = (n + 1.0 for n in counts)
    divisor = math.sqrt((a+b)*(a+c)*(b+d)*(c+d))
    return (a*d - b*c) / divisor


def _bin(features):
    """Public buffered fraction and elapsed budget fraction, two axes."""
    pending, progress = features[13], features[12]
    return f"{int(pending >= .25)}:{min(2, int(progress * 3))}"


def _next_possible(features):
    # The labs use 4–6 actions. Fractions <= .25 therefore leave exactly
    # one action remaining for nonterminal states. No subsequent probe fits.
    return features[11] > .25


class ForecastModel:
    def __init__(self, params):
        self.params = params

    def to_dict(self):
        return self.params

    def score(self, domain, candidates, history, probabilities):
        """Score each currently legal action with public inputs only.

        probabilities must cover exactly the visible probe IDs. History is
        accepted for the shared policy interface; feedback and clock context
        are already in the candidate features. Returns direct and peer gain
        in bits, plus bounded expected_next and arrival_opportunity proxies.
        """
        del history
        if domain not in self.params or domain not in DOMAINS:
            raise ValueError("unfitted domain")
        if not candidates:
            return {}
        by_id = {c.action_id: c for c in candidates}
        if len(by_id) != len(candidates) or STOP not in by_id:
            raise ValueError("invalid shortlist")
        probes = {a: c for a, c in by_id.items() if a not in (STOP, WAIT)}
        if set(probes) != set(probabilities):
            raise ValueError("provide probabilities for visible probes only")
        for p in probabilities.values():
            entropy(p)
        context = by_id[STOP].features
        next_possible = _next_possible(context)
        domain_params = self.params[domain]
        arrival = 0.0
        if domain == "infil" and WAIT in by_id and next_possible:
            arr = domain_params["arrival"]
            arrival = arr["bins"].get(_bin(context), arr["global"])

        # This is an optimistic opportunity proxy, not a calibrated chance
        # that a specific second action will find a target. Taking max avoids
        # an additional independence assumption about future arrivals.
        def opportunity(ps):
            if not next_possible:
                return 0.0
            return max([arrival, *ps])

        output = {}
        for action, candidate in by_id.items():
            if action == STOP:
                direct = peers = next_value = arrival_value = 0.0
            elif action == WAIT:
                direct = peers = 0.0
                next_value = opportunity(probabilities.values())
                arrival_value = arrival
            else:
                p = probabilities[action]
                direct = entropy(p)
                peers = 0.0
                after_positive = []
                after_negative = []
                for other, neighbor in probes.items():
                    if action == other:
                        continue
                    q = probabilities[other]
                    if candidate.group == neighbor.group:
                        rho = domain_params["relation_correlation"]
                        positive, negative = conditional_peer(p, q, rho)
                        peers += peer_gain(p, q, rho)
                    else:
                        positive = negative = q
                    after_positive.append(positive)
                    after_negative.append(negative)
                next_value = (p * opportunity(after_positive) +
                              (1.0-p) * opportunity(after_negative))
                arrival_value = arrival
            output[action] = {
                "information_gain": direct + peers,
                "peer_information_gain": peers,
                "expected_next": max(0.0, min(1.0, next_value)),
                "arrival_opportunity": arrival_value,
            }
        return output


def fit_forecast(train_scenarios):
    """Fit group dependence and future-arrival rates using TRAIN labels only."""
    train = tuple(train_scenarios)
    if not train or any(s.split != "train" for s in train):
        raise ValueError("forecast fit requires nonempty train-only scenarios")
    if any(s.domain not in DOMAINS for s in train):
        raise ValueError("invalid scenario domain")
    pair_counts = {d: {"linked": [0]*4, "unlinked": [0]*4} for d in DOMAINS}
    # Counts are directional pairs, so reversing yields the same correlation.
    arrivals = {d: defaultdict(lambda: [0, 0]) for d in DOMAINS}
    scenario_counts = {d: 0 for d in DOMAINS}

    for scenario in train:
        domain = scenario.domain
        scenario_counts[domain] += 1
        items = scenario._items  # guarded by the split check above
        for i, a in enumerate(items):
            for j, b in enumerate(items):
                if i == j:
                    continue
                relation = "linked" if a.group == b.group else "unlinked"
                pair_counts[domain][relation][2*int(a.target)+int(b.target)] += 1

        if domain != "infil":
            continue
        episode = scenario.new_episode()
        # Arrival counts depend only on the public clock. Deterministically
        # exercise all buffered windows with WAIT, then probe or stop to
        # complete. The supervised arrival label is not supplied to choices.
        while not episode.done:
            candidates = episode.observe()
            by_id = {c.action_id: c for c in candidates}
            if WAIT in by_id and episode.turn + 1 < scenario.budget:
                label = any(i.target and i.arrival == episode.turn + 1 for i in items)
                counts = arrivals[domain][_bin(by_id[STOP].features)]
                counts[0] += 1
                counts[1] += int(label)
            if WAIT in by_id:
                action = WAIT
            else:
                action = min((a for a in by_id if a not in (STOP, WAIT)), default=STOP)
            episode.step(action)

    params = {}
    for domain, count in scenario_counts.items():
        if not count:
            continue
        counts = pair_counts[domain]
        linked, unlinked = _phi(counts["linked"]), _phi(counts["unlinked"])
        # Remove the episode-wide association (e.g. null vs positive episode)
        # as a conservative adjustment; this is a heuristic excess coefficient.
        rho = max(-.95, min(.95, linked - unlinked))
        arrival_rows = arrivals[domain]
        total = sum(v[0] for v in arrival_rows.values())
        positives = sum(v[1] for v in arrival_rows.values())
        rate = (positives + 1)/(total + 2) if total else 0.0
        fitted = {k: (hit + SMOOTHING*rate)/(n+SMOOTHING)
                  for k, (n, hit) in sorted(arrival_rows.items())}
        params[domain] = {
            "train_scenarios": count,
            "linked_label_pair_counts": counts["linked"],
            "unlinked_label_pair_counts": counts["unlinked"],
            "linked_phi": linked,
            "unlinked_phi": unlinked,
            "relation_correlation": rho,
            "arrival": {
                "opportunities": total, "positive_arrivals": positives,
                "global": rate, "bins": fitted,
                "bin_counts": {k: v for k, v in sorted(arrival_rows.items())},
            },
        }
    report = {
        "method": ("Bernoulli label entropy + sum of linked-peer mutual information; "
                   "one-step opportunity proxy from posterior visible probabilities "
                   "and learned next-window relevant arrival rates"),
        "split": "train-only",
        "pair_prior_pseudocount": 1.0,
        "arrival_bin_smoothing": SMOOTHING,
        "domains": params,
    }
    return ForecastModel(params), report
