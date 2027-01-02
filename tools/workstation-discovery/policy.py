"""Release-first replay. Additional proposals are review-only and cannot launch work."""

import time
from dataclasses import dataclass

import numpy as np

from neighbors import Readout
from readiness import qualified
from studio import LENSES, Release, decide, features, packed

ARMS = (
    "release",
    "link_only",
    "readiness",
    "previous",
    "guard",
    "guard_eligible",
    "guard_raw",
    "guard_pca",
    "selective",
    "eager",
)
CUTOFF = 0.90


@dataclass
class Recommendation:
    primary: np.ndarray
    recommendation: np.ndarray
    reviewed: np.ndarray
    withheld: np.ndarray
    trace: list
    lens: np.ndarray

    def decisions(self):
        names = LENSES

        def name(index):
            return names[self.lens[index]] if index >= 0 else None

        return [
            {
                "primary": name(a),
                "suggestion": name(b),
                "review_only": bool(b >= 0 and a != b),
                "withheld": bool(w),
            }
            for a, b, w in zip(
                self.primary, self.recommendation, self.withheld, strict=True
            )
        ]


class Controller:
    """Rank already eligible native inputs. Preserve the original decision alongside review."""

    def __init__(self, panel, model, training, arm="release", seed=42):
        if panel not in ("complete", "sampled") or arm not in ARMS:
            raise ValueError("Unknown panel or arm")
        self.panel, self.arm = panel, arm
        self.primary = Release(model)
        self.experts = {}
        # The sampled release head is authoritative. Skip even the cost of fitting reviewers.
        if panel == "complete" and arm in (
            "previous",
            "guard_raw",
            "guard_pca",
            "selective",
            "eager",
        ):
            names = {"guard_raw": ("raw",), "guard_pca": ("pca",)}.get(
                arm, ("pca", "pursuit")
            )
            x = features(packed(training["items"]))
            for method in names:
                self.experts[method] = Readout(method, seed, x, training["y"])

    def recommend(self, items, groups, n):
        """groups[i] maps eligible proposal i to case 0..n-1. No key or target arguments."""
        groups = np.asarray(groups)
        if groups.size and not np.issubdtype(groups.dtype, np.integer):
            raise ValueError("Group indices must be integers")
        groups = groups.astype(int, copy=False)
        if any(not t.get("fields", t)["eligible"] for t in items):
            raise ValueError("Provide only eligible proposals")
        if any(("fields" in t) != (self.panel == "sampled") for t in items):
            raise ValueError("Wrong panel for these proposals")
        if (
            n < 0
            or groups.shape != (len(items),)
            or (groups < 0).any()
            or (groups >= n).any()
        ):
            raise ValueError("Invalid case map")
        trace = []
        start = time.perf_counter_ns()

        def stage(primitive, label, detail, active=True):
            nonlocal start
            stop = time.perf_counter_ns()
            trace.append(
                {
                    "primitive": primitive,
                    "label": label,
                    "detail": detail,
                    "active": bool(active),
                    "ms": (stop - start) / 1.0e6 if active else None,
                }
            )
            start = time.perf_counter_ns()

        if not items:
            empty = np.full(n, -1, int)
            stage(
                "Perception",
                "No eligible plans",
                "All cases abstain. No scorer or reviewer runs.",
            )
            return Recommendation(
                empty,
                empty.copy(),
                np.zeros(n, bool),
                np.zeros(n, bool),
                trace,
                np.empty(0, int),
            )
        batch = packed(items)
        if not all(np.isfinite(a).all() for a in (batch[0][0], batch[1][0], batch[2])):
            raise ValueError("Nonfinite evidence")
        lens = batch[-1]
        stage(
            "Perception",
            "Read eligible plans",
            f"{len(items)} candidates in {n} profiles.",
        )
        encoded = self.primary.encode(batch)
        stage(
            "Memory",
            "Pool observed evidence",
            "Column and pair evidence enter the pinned release head.",
        )
        logits, _ = self.primary.predict(encoded)
        best = decide(logits, groups, n)
        launched = (best >= 0) & (logits[best] > self.primary.threshold)
        primary = np.where(launched, best, -1)
        stage(
            "Prediction",
            "Score with Deep Sets",
            f"{int(launched.sum())} release choices. Ties retain the first plan.",
        )
        chosen = primary.copy()
        withheld = np.zeros(n, bool)
        reviewed = np.zeros(n, bool)
        enabled = self.panel == "complete" and self.arm != "release"
        check_links = enabled and self.arm != "readiness"
        if check_links:
            # CandidateSet.pairs[*][2] is the row fraction in jointly recurring blocks of size 2..24.
            # Full profiles alone can support this absence check. Marginal recurrence is insufficient.
            candidates = np.flatnonzero(launched & (lens[best] == 1))
            repeated = (batch[1][0][:, :, 2] > 0).any(axis=1)
            withheld[candidates] = ~repeated[best[candidates]]
            chosen[withheld] = -1
        stage(
            "Attention",
            "Require a repeated pair",
            f"{int(withheld.sum())} link proposals lacked a recurring pair and were withheld."
            if check_links
            else "A sampled absence cannot rule out a link. Keep the shipped result."
            if self.panel == "sampled"
            else "Release replay without the optional evidence check.",
            check_links,
        )
        # A group can be withheld only for the lens the scorer selected.
        # The primary outcome always records the unmodified model decision.
        check_support = enabled and self.arm not in ("link_only", "previous")
        if check_support:
            ready = np.flatnonzero(launched & (lens[best] == 2))
            for group in ready:
                if not qualified(items[primary[group]].get("support")):
                    withheld[group] = True
                    chosen[group] = -1
            stage(
                "Attention",
                "Verify class support",
                f"{int(withheld[ready].sum())} of {len(ready)} readiness suggestions lacked verified support across all three ordered splits.",
            )
        if self.experts or (enabled and self.arm == "guard_eligible"):
            # No promotion of a blocked link or an unqualified readiness check.
            # Consider a runner-up change plan only when the release head originally abstained.
            review_indices = np.flatnonzero((lens == 0) & ~launched[groups])
            reviewed[groups[review_indices]] = True
            indices = np.arange(len(items)) if self.arm == "eager" else review_indices
            if indices.size:
                if self.experts:
                    values = features(packed([items[i] for i in indices]))
                else:
                    stage(
                        "Association",
                        "Use eligibility alone",
                        f"{len(indices)} eligible change candidates. Preserve input order.",
                    )
                support = np.ones(len(indices))
                for key, expert in self.experts.items():
                    prob, _ = expert.score(values)
                    support = np.minimum(support, prob)
                    label = {
                        "pca": "PCA neighborhood",
                        "raw": "Full feature neighborhood",
                        "pursuit": "Projection pursuit",
                    }[key]
                    stage(
                        "Association",
                        label,
                        f"{len(indices)} candidates scored using only training neighbors and cluster support.",
                    )
                mask = np.isin(indices, review_indices) & (support >= CUTOFF)
                top_support = np.zeros(n)
                for candidate, vote in zip(indices[mask], support[mask], strict=True):
                    group = groups[candidate]
                    # Stable selection of highest joint support in each case.
                    if chosen[group] < 0 or vote > top_support[group]:
                        chosen[group] = candidate
                        top_support[group] = vote
        if not reviewed.any() and (self.panel == "sampled" or self.arm == "selective"):
            stage(
                "Association",
                "Skip secondary projections",
                "No eligible complete-profile changes need review.",
                False,
            )
        extra = int(((primary < 0) & (chosen >= 0)).sum())
        stage(
            "Attention",
            "Separate review suggestions",
            f"{extra} additional leads for inspection. Original decisions remain available. No product runs.",
        )
        return Recommendation(primary, chosen, reviewed, withheld, trace, lens)
