"""Frozen populations, objective and splits for controlled Two-Labs research."""
from dataclasses import replace
import hashlib
import random
from labs_scenarios import DOMAINS, generate_scenarios

TRAIN_SEED = 643891
CALIBRATION_SEED = 2839175
FRESH_SEED = 2784301
SHIFT_SEED = 3049167
SEALED_SHIFT_SEED = 4918273
FIT_SEEDS = (20261225, 20261226, 20261227)
TRAIN_PER_FAMILY = 20
CALIBRATION_PER_FAMILY = 8
TEST_PER_FAMILY = 12
EPOCHS = 5
BATCH = 16
FUSION_WEIGHT = .50
UTILITY_WEIGHTS = {"hit": 1.0, "false_probe": -.14, "wait": -.18, "null_no_probe": .45}


def utility(metrics):
    return (UTILITY_WEIGHTS["hit"]*metrics["hits"]
            + UTILITY_WEIGHTS["false_probe"]*metrics["false_probes"]
            + UTILITY_WEIGHTS["wait"]*metrics["waits"]
            + UTILITY_WEIGHTS["null_no_probe"]*int(metrics["null_no_probe"]))


def cases(split, seed, per_family, *, shifted=False):
    """Seed-qualified IDs; shift every item without looking at target labels."""
    result = []
    for domain in DOMAINS:
        for s in generate_scenarios(domain, split, per_family=per_family, seed=seed):
            s = replace(s, scenario_id=f"{seed}/{s.scenario_id}")
            if shifted:
                if split != "heldout":
                    raise ValueError("shift is evaluation-only")
                rng = random.Random(f"two-labs-shift-v1/{s.scenario_id}")
                items = []
                for item in s._items:
                    cues = [min(1., max(0., x + rng.gauss(0., .10))) for x in item.cues]
                    # Measurement degradation and streaming lag apply to all
                    # items, not just targets or confounders.
                    cues[6] *= .70
                    cues[7] *= .80
                    delayed = s.domain == "infil" and item.arrival > 0
                    arrival = item.arrival + int(delayed and rng.random() < .5)
                    items.append(replace(item, cues=tuple(cues), arrival=arrival))
                s = replace(s, _items=tuple(items))
            result.append(s)
    return tuple(result)


def population_fingerprint(cases):
    return [hashlib.sha256(repr((s.domain,s.budget,s._items)).encode()).hexdigest() for s in cases]


def assert_disjoint(*populations):
    seen, ids, reports = set(), set(), []
    for pop in populations:
        fingerprints = population_fingerprint(pop)
        current_ids = [s.scenario_id for s in pop]
        if (len(set(fingerprints)) != len(fingerprints) or len(set(current_ids)) != len(current_ids)
                or seen.intersection(fingerprints) or ids.intersection(current_ids)):
            raise ValueError("overlapping case populations")
        seen.update(fingerprints); ids.update(current_ids)
        reports.append({"episodes": len(pop), "scenario_ids": current_ids,
                        "content_sha256":hashlib.sha256("".join(fingerprints).encode()).hexdigest()})
    return reports
