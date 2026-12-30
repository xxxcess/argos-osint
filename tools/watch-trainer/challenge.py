"""Open synthetic Vigil stress test. Never generate a sealed qualification receipt."""

import argparse
import hashlib
import json
import random
from collections import Counter

from development import EPOCHS, FIT_SEEDS, crossed, inputs
from holdout_v2 import STRATA
from network import fit, forward, probabilities
from scenarios import ACTIONS, FEATURES, eligible, encode, record, retained_rows
from summary import BoundedPastSummary
from train import MODEL, build, calibrate, predict, serialized

import numpy as np

SEED = 20261215
CONTRACT = "singleton"


def case(group, index, *, seed=SEED):
    """Build a session from scratch. Only observation data enter the encoder."""
    rng = random.Random(f"{seed}/{group}/{index}")
    now = 1_805_000_000_000 + rng.randrange(86_400_000)
    host = f"{index}.invalid"
    digest = hashlib.sha256(host.encode()).hexdigest()
    addr = f"2001:db8:5::{index+1:x}"
    rows = []
    variant = index % 4
    desired = ("wait",)

    def add(age, kind, subject, **fields):
        rows.append(record(kind, subject, now - age, **fields))

    def attempt(age, destination=host):
        add(age, "request", "sync", app="Fleetworks", host=destination, count=1)

    # Shared workstation background with no matching path, tool or destination.
    for j in range(rng.randrange(2, 13)):
        age = rng.randint(20_000, 3_599_999)
        if rng.randrange(2):
            add(age, "file", f"inbox/{j}", sha256="0" * 64)
        else:
            add(age, "socket", "[2001:db8::1]:443", ip="2001:db8::1", app="backup")

    if group in ("rapid_requests", "competing_hosts", "simultaneous_cues"):
        count = rng.choice((2, 3, 5, 7, 8, 9, 13, 16))
        retry = group != "competing_hosts" and variant != 3
        link = group != "rapid_requests" and variant != 3
        if link:
            add(rng.choice((750, 14_999, 15_001, 59_999, 60_001, 599_999)),
                "file", "incoming", host=host, sha256=digest)
        age = 0
        for j in range(count):
            age += rng.choice((200, 1700, 4200, min(500 * 2**j, 12_000)))
            attempt(age, host if retry and j % 2 == 0 else f"{j}.other.invalid")
        attempt(0)
        if retry and link:
            desired = ("link_host", "review_job")
        elif link:
            desired = ("link_host",)
        elif retry:
            desired = ("review_job",)
        else:
            desired = ("destination",)
    elif group == "retention_chronology":
        age = (600_000, 600_001, -1, 59_999)[variant]
        add(age, "file", "import", host=host, sha256=digest)
        for j in range(rng.choice((7, 8, 9, 31, 32, 33))):
            attempt(rng.randrange(16_000, 59_998), f"{j}.other.invalid")
        attempt(0)
        # Label against the full causal window, even when the encoder drops a row.
        desired = ("link_host",) if 0 <= age <= 600_000 else ("destination",)
    elif group == "file_history":
        path = "source.csv"
        add(rng.randint(5_000, 550_000), "file", path if variant == 1 else "backup",
            sha256=digest if variant == 0 else "1" * 64)
        add(0, "file", path, sha256=digest)
        if variant <= 1:
            desired = ("file_history",)
    elif group == "interface_baseline":
        rate = rng.randint(512, 1_000_000)
        for j in range(rng.randint(5, 16), 0, -1):
            add(j * 5000, "interface", "vpn" if variant == 2 else "wifi",
                duration_ms=5000, sent=rate * 5, received=rng.randrange(10**6))
        if variant == 3:
            add(2500, "gap", "wifi")
        add(0, "interface", "wifi", duration_ms=5000, sent=rate * (5 if variant == 1 else 75),
            received=rng.randrange(10**6))
        if variant == 0:
            desired = ("baseline",)
    elif group == "socket_continuity":
        for j in range(1, rng.randint(3, 10)):
            add(j * 15_000, "socket", f"[{addr}]:443", ip=addr, app="mail", count=1)
        ip = "2001:db8:6::1" if variant == 1 else addr
        add(0, "socket", f"[{ip}]:443", ip=ip, app="editor" if variant == 0 else "mail", count=1)
        desired = (("applications",), ("destination",), ("wait",), ("wait",))[variant]
    elif group == "wait_incomplete":
        add(rng.randrange(1, 5000), "gap", "interface")
        add(0, "interface", "interface", duration_ms=rng.choice((1000, 5000, 15000)),
            sent=rng.randrange(10**7), received=rng.randrange(10**6))
    elif group == CONTRACT:
        add(0, ("gap", "removed", "lookup", "file")[variant], "missing")
    else:
        raise ValueError("Unknown stratum")
    focus = rows.pop()
    rows.sort(key=lambda row: row["at_ms"])
    rows.append(focus)
    for i, event in enumerate(rows, 1):
        event["id"] = i
    return dict(observations=rows, group=group, desired=desired)


def panel():
    return [case(group, i) for group in (*STRATA, CONTRACT)
            for i in range(256 if group == CONTRACT else 400)]


def score(rows, selected):
    counts = Counter()
    for row, action in zip(rows, selected, strict=True):
        desired, group = row["desired"], row["group"]
        if not eligible(row["observations"][-1])[ACTIONS.index(action)]:
            counts["unsupported"] += 1
        if group == CONTRACT:
            counts["contract"] += 1
            counts["contract_ok"] += action == "wait"
            continue
        if len(desired) > 1:
            counts["ambiguous"] += 1
            counts["acceptable"] += action in desired
            continue
        target, = desired
        counts[group] += 1
        counts[group + "_ok"] += target == action
        if target == "wait":
            counts["wait"] += 1
            counts["unnecessary"] += action != "wait"
        else:
            counts["non_wait"] += 1
            counts["missed"] += action == "wait"
        if group in STRATA[:2] and target in ("review_job", "link_host"):
            counts[target] += 1
            counts[target + "_ok"] += action == target
            visible = any(event["kind"] == ("file" if target == "link_host" else "request")
                          and event["host"] == row["observations"][-1]["host"]
                          for _, _, event in retained_rows(row["observations"]))
            if not visible:
                counts[target + "_omitted"] += 1
    rates = {group: counts[group + "_ok"] / counts[group] for group in STRATA}
    return dict(counts=dict(counts), unsupported=counts["unsupported"],
                macro=sum(rates.values()) / len(rates), by_stratum=rates)


def retention_visibility_audit(rows):
    """Compare raw 32-slot retention against BoundedPastSummary on retention_chronology."""
    positive_total = 0
    raw_omitted = 0
    summary_omitted = 0
    negative_total = 0
    summary_false_links = 0
    for row in rows:
        if row["group"] != "retention_chronology":
            continue
        events = row["observations"]
        focus = events[-1]
        _, meta = BoundedPastSummary.from_history(events).features_for(focus)
        raw_visible = any(
            event["kind"] == "file" and event["host"] == focus["host"]
            for _, _, event in retained_rows(events)
        )
        if row["desired"] == ("link_host",):
            positive_total += 1
            if not raw_visible:
                raw_omitted += 1
            if not meta["has_matching_host_link"]:
                summary_omitted += 1
        else:
            negative_total += 1
            if meta["has_matching_host_link"]:
                summary_false_links += 1
    return dict(
        positive_total=positive_total,
        raw_omitted=raw_omitted,
        summary_omitted=summary_omitted,
        negative_total=negative_total,
        summary_false_links=summary_false_links,
    )


def training_split(split, feature_set="relational"):
    base, mask, labels, rows, _ = build(split, None)
    tensor, augmented, _ = crossed(rows, base, mask, SEED)
    return inputs(augmented, tensor, feature_set), mask, labels


def calibrate_cost_sensitive(logits, masks, truth, *, miss_weight=1.15, unnecessary_weight=1.25):
    """Select probability threshold on calibration split with fine grid and balanced cost."""
    wait_idx = ACTIONS.index("wait")
    # Only the act/wait decision depends on the cutoff. Share the masked
    # softmax and top choice across the entire 23-point sweep.
    probs = probabilities(logits, masks)
    choices = probs.argmax(axis=1)
    grid = np.arange(50, 96, 2) / 100.0
    confident = probs.max(axis=1) >= grid.astype(probs.dtype)[:, None]
    acts = confident & (choices != wait_idx)
    required = truth != wait_idx
    missed = np.count_nonzero(~acts & required, axis=1)
    unnecessary = np.count_nonzero(acts & ~required, axis=1)
    wrong_tool = np.count_nonzero(acts & required & (choices != truth), axis=1)
    costs = miss_weight * missed + unnecessary_weight * unnecessary + 1.25 * wrong_tool
    # Equal costs favor the highest threshold, as in the ascending sweep.
    return float(grid[::-1][costs[::-1].argmin()])


def run(compare):
    rows = panel()
    base = np.stack([encode(row["observations"]) for row in rows])
    masks = np.array([eligible(row["observations"][-1]) for row in rows])
    checkpoint = (MODEL / "v1.json").read_bytes()
    artifact = json.loads(checkpoint)
    if artifact["actions"] != list(ACTIONS) or artifact["features"] != list(FEATURES):
        raise ValueError("Frozen feature or action order changed")
    frozen = {k: np.array(v) for k, v in artifact["weights"].items()}

    def evaluate(x, weights, threshold, pooling="sqrt"):
        choices = predict(forward(x, weights, pooling)[0], masks, threshold)
        return dict(score=score(rows, [ACTIONS[i] for i in choices]), threshold=float(threshold),
                    parameters=sum(v.size for v in weights.values()))

    digest = hashlib.sha256()
    for row in rows:
        digest.update(serialized(row).encode())
    report = dict(intent="open_development_only", seed=SEED, numpy=np.__version__,
                  panel_sha256=digest.hexdigest(), checkpoint_sha256=hashlib.sha256(checkpoint).hexdigest(),
                  frozen=evaluate(base, frozen, artifact["threshold"]))
    if compare:
        x, mask, labels = training_split("train", "relational")
        c, allowed, truth = training_split("calibration", "relational")
        test = inputs(rows, base, "relational")
        report["crossed_relational"] = []
        for seed in FIT_SEEDS:
            weights = fit(x, mask, labels, seed, epochs=EPOCHS)
            cutoff = calibrate(forward(c, weights)[0], allowed, truth)
            report["crossed_relational"].append(dict(seed=seed, **evaluate(test, weights, cutoff)))

        bx, bmask, blabels = training_split("train", "bounded_summary")
        bc, ballowed, btruth = training_split("calibration", "bounded_summary")
        btest = inputs(rows, base, "bounded_summary")
        report["crossed_bounded_summary_attn"] = []
        for seed in FIT_SEEDS:
            weights = fit(
                bx, bmask, blabels, seed, epochs=EPOCHS, pooling="attn_count",
                weight_decay=1e-3, cosine_lr=True, label_smoothing=0.01, max_grad_norm=5.0,
            )
            cutoff = calibrate_cost_sensitive(forward(bc, weights, "attn_count")[0], ballowed, btruth)
            report["crossed_bounded_summary_attn"].append(
                dict(seed=seed, **evaluate(btest, weights, cutoff, pooling="attn_count"))
            )
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compare", action="store_true", help="Run all five development fits in memory")
    print(serialized(run(parser.parse_args().compare)), end="")
