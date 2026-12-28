"""Compare check priorities under the adaptive scorer's existing deferral veto."""
import argparse
import json
from time import thread_time_ns

import torch

from primitives import combine
from review_select import (aggregate, benchmark, fit_domain, fit_gate, replay, score,
                           snapshots, vigil, workstation)


class ParallelReview:
    """Preserve local check priorities alongside the GRU/graph refinement."""
    def __init__(self, policy):
        self.policy = policy
        self.memory = policy.memory

    def __call__(self, x, prior, legal, left, h):
        group = self.policy(x, prior, legal, left, h)
        out = combine(prior.numpy(), group[:, :-1].numpy(), legal.numpy())
        return torch.cat((torch.from_numpy(out.scores), group[:, -1:]), -1)


@torch.inference_mode()
def compare(cases, scorer, policy, margin, density, gate):
    reference = benchmark(cases, scorer, policy, margin, density, gate)
    rows = []
    actor = ParallelReview(policy)
    for panel in cases:
        x = [c.inputs for c in panel.checks]
        start = thread_time_ns()
        r = replay("guarded", actor, x, score(scorer, x), margin, density,
                   lambda j: panel.checks[j].useful)
        r["ms"] = (thread_time_ns() - start) / 1e6
        r["available"] = sum(c.useful for c in panel.checks)
        rows.append(r)
    reference["parallel"] = aggregate(rows)
    return reference


def run(domain):
    groups, scorer, policy, info = fit_domain(domain)
    margin, density = info["margin"], info["ranking"] == "per_work"
    gate = fit_gate(groups["train"], scorer, policy, margin, density)
    args = scorer, policy, margin, density, gate
    info["holdout"] = compare(groups["holdout"], *args)
    if domain == workstation:
        info["snapshots"] = compare([p for p, _ in snapshots()], *args)
    return info


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("domain", choices=("workstation", "vigil"))
    torch.set_num_threads(1)
    name = parser.parse_args().domain
    print(json.dumps(run(workstation if name == "workstation" else vigil), allow_nan=False))
