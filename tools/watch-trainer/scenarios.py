"""Deterministic offline Watch episodes. Intent labels stay outside observations."""

from bisect import bisect_left
import hashlib
import math
import random

import numpy as np

KINDS = ("file", "removed", "interface", "socket", "request", "gap", "lookup")
KIND_FLAGS = {kind: tuple(kind == candidate for candidate in KINDS) for kind in KINDS}
UNKNOWN_KIND = (False,) * len(KINDS)
ACTIONS = ("file_history", "link_host", "baseline", "applications",
           "destination", "review_job", "wait")
FEATURES = (*KINDS, "host", "ip", "sha256", "app", "same_host", "same_ip",
            "same_digest", "same_subject", "same_app", "sent_rate", "received_rate",
            "sample_seconds", "age", "focus")
# Disjoint workstation identities, network blocks and calendar ranges.
SPLITS = {"train": (0, 9600), "calibration": (1, 1600), "development": (2, 1920), "holdout": (3, 1600)}
SEED = 913577


def eligible(event):
    choices = ["wait"]
    if event["kind"] == "file" and event.get("sha256"):
        choices.append("file_history")
    if event["kind"] in ("file", "request") and event.get("host"):
        choices.extend(["link_host", "destination"])
    if event["kind"] == "request":
        choices.append("review_job")
    if event["kind"] == "socket":
        choices.extend(["applications", "destination"])
    if event["kind"] == "interface":
        choices.extend(["baseline", "applications"])
    return [a in choices for a in ACTIONS]


def features(row, focus, current):
    """No absolute times, raw strings, warning labels or text enter the model."""
    duration = row["duration_ms"] / 1000
    age = max(0, focus["at_ms"] - row["at_ms"]) / 1000
    keys = ("host", "ip", "sha256", "app")
    matches = ("host", "ip", "sha256", "subject", "app")
    rates = (0., 0.)
    if duration:
        rates = [min(1., math.log2(1 + row[k] / duration) / 30) for k in ("sent", "received")]
    return [*KIND_FLAGS.get(row["kind"], UNKNOWN_KIND), *[bool(row.get(k)) for k in keys],
            *[not current and bool(row.get(k)) and row[k] == focus.get(k) for k in matches],
            *rates, min(1., duration / 60), math.log2(1 + age) / 12, current]


def retained_rows(events):
    focus = events[-1]
    slots = [0] * 4
    for row in reversed(events[-33:-1]):
        age = focus["at_ms"] - row["at_ms"]
        if (focus["id"] and row["id"] >= focus["id"]) or not 0 <= age <= 3_600_000:
            continue
        # Exact boundaries stay in the younger frame, matching the native encoder.
        index = 3 - bisect_left((15_000, 60_000, 600_000), age)
        if slots[index] < 8:
            yield index, slots[index], row
            slots[index] += 1


def encode(events):
    focus = events[-1]
    frames = np.zeros((5, 8, len(FEATURES)))
    for index, slot, row in retained_rows(events):
        frames[index, slot] = features(row, focus, False)
    frames[-1, 0] = features(focus, focus, True)
    return frames


def record(kind, subject, at_ms, **fields):
    return dict(dict(id=0, at_ms=at_ms, kind=kind, subject=subject, detail="",
                     host=None, ip=None, sha256=None, app=None, sent=0,
                     received=0, count=0, duration_ms=0, warning=None, reviewed=False, decision=None), **fields)


def episode(split, index):
    partition, _ = SPLITS[split]
    rng = random.Random(SEED + 100_000 * partition + index)
    source = f"station-{partition}-{index % 64}"
    stem = f"{source}-{index}"
    # 7 days per partition, with an embargo of at least 20 days between splits.
    now = 1_760_000_000_000 + partition * 30 * 86_400_000 + rng.randrange(7 * 86_400_000)
    host = stem + ".invalid"
    addr = ("192.0.2.", "198.51.100.", "203.0.113.")[partition] + str(index % 253 + 1) if partition < 3 else f"2001:db8:4::{index+1:x}"
    app = rng.choice(["Browser", "Sync", "Mail", "Embedded"])
    interface = rng.choice(["en0", "en1", "eth0", "wlan0", "tun0"]) + " · " + hashlib.sha256(source.encode()).hexdigest()[:12]
    def digest(s):
        return hashlib.sha256((stem + "/" + s).encode()).hexdigest()

    path = f"staged-datasets/{stem}." + rng.choice(["json", "csv", "txt", "log"])
    job = rng.choice(["urlscan_search", "crtsh_certificates", "osv_package", "ripestat_network_info"])
    events = []
    def put(age, kind, name, **fields):
        if kind == "file":
            size = (int(fields["sha256"][:8], 16) % 2_000_000) if fields.get("sha256") else 12_000_000
            fields.update(count=size, detail=f"Observed · {size} bytes")
            if not fields.get("sha256"):
                fields["detail"] = f"Hash pending · {size} bytes"
        elif kind == "socket":
            ip = fields["ip"]
            name = f"[{ip}]:443" if ":" in ip else f"{ip}:443"
            fields["count"] = rng.randint(1, 8)
            fields["detail"] = f'{fields["count"]} established TCP · snapshot only'
        elif kind == "interface":
            fields["count"] = (fields["received"] + fields["sent"]) // rng.randint(500, 1400)
            fields["detail"] = "{sent} B sent · {received} B received · {count} packets".format(**fields)
        elif kind == "request":
            fields.update(count=1, app="Fleetworks", detail=f"HTTP attempt · {stem} · outcome unknown")
        events.append(record(kind, name, now - age, **fields))

    def sample(age, channel, send_rate):
        duration = rng.choice([3000, 5000, 10000, 15000])
        put(age, "interface", channel, sent=int(send_rate * duration / 1000),
            received=rng.randint(0, 10**7), duration_ms=duration)

    # Mix in unrelated events, including denser workloads on previously unseen sources.
    for j in range(rng.randrange(0, (7, 8, 12, 17)[partition])):
        age = rng.randint(1, 4_000_000)
        noise = rng.choice(["file", "request", "socket", "interface", "removed"])
        if noise == "interface":
            sample(age, "other0", rng.randrange(10**6))
        elif noise == "socket":
            put(age, noise, "TCP", app="Updater", ip="2001:db8::" + str(j+1))
        elif noise == "file":
            put(age, noise, path + ".tmp", sha256=digest(str(j)))
        elif noise == "request":
            put(age, noise, "other-job", host=f"service-{j}.invalid")
        else:
            put(age, noise, path + ".bak")

    scenario = rng.choice((
        "same_content", "path_updated", "routine_file", "digest_missing", "host_in_file",
        "request_after_file", "file_after_request", "unrelated_host", "expired_link",
        "new_host", "retry", "request_gap", "known_service", "new_destination",
        "changed_app", "unknown_owner", "rate_jump", "typical_transfer", "cold_start",
        "interface_switch", "counter_gap", "partial", "removal", "delayed_record",
    ))
    if partition < 2 and index % 3 == 0:
        # Normal periodic workloads and co-occurring evidence. Both are common
        # in a five-second device sampler even if a file watcher is quiet.
        scenario = rng.choice(("continuous_upload", "batch_backup", "busy_idle", "rolling_jump",
                               "csv_with_retries", "same_tool_different_target",
                               "frequent_app", "prior_connection", "overlapping_jobs"))
    if split == "development" and index % 5 == 0:
        # A retained, previously inspected stress set. Never report as blind.
        scenario = rng.choice(("stale_replaced_file", "competing_retry", "split_transfer",
                               "app_restart", "new_port", "import_storm"))
    # Half of the untouched partition combines new kinds of overlapping evidence.
    if split == "holdout" and index % 2 == 0:
        scenario = rng.choice(("archive_rename", "rotated_input", "shared_workload", "brief_gap",
                               "vpn_handoff", "multi_job_link", "ipv6_reappearance", "burst_retry"))
    target = "wait"
    lag = rng.randint(100, 590_000)
    if scenario in ("archive_rename", "rotated_input"):
        for n in range(4):
            put(lag + n * 1000, "file", path + f".{n}", sha256=digest(str(n)))
        put(lag // 2, "removed", path + ".0")
        put(0, "file", path, sha256=digest("2" if scenario == "archive_rename" else "x"))
        if scenario == "archive_rename":
            target = "file_history"
    elif scenario in ("shared_workload", "brief_gap", "vpn_handoff"):
        rate = rng.uniform(10000, 900000)
        for n in range(1, 7):
            sample(n * 5000, "other0" if scenario == "vpn_handoff" else interface, rate)
            put(n * 5000, "socket", "TCP", ip=addr, app=app)
        if scenario == "brief_gap":
            put(4000, "gap", interface)
        sample(0, interface, rate * 12)
        if scenario == "shared_workload":
            target = "baseline"
    elif scenario == "multi_job_link":
        for n in range(4):
            put(lag + n * 1000, "request", job, host=f"other-{n}.invalid")
        put(lag, "file", path, sha256=digest("file"), host=host)
        put(0, "request", job, host=host)
        target = "link_host"
    elif scenario == "ipv6_reappearance":
        put(lag + 30000, "socket", "TCP", ip=addr, app=app)
        put(lag, "socket", "TCP", ip="2001:db8:4::ffff", app=app)
        put(0, "socket", "TCP", ip=addr, app=app)
    elif scenario == "burst_retry":
        for n in range(4):
            put((n + 1) * 2000, "request", job, host=host)
        put(0, "request", job, host=host)
        target = "review_job"
    elif scenario in ("continuous_upload", "batch_backup", "busy_idle", "rolling_jump"):
        rate = 10**rng.uniform(2, 6.8)
        period = rng.choice([2, 3, 4])
        for n in range(rng.randint(10, 24), -1, -1):
            channel = interface
            multiplier = rng.uniform(.8, 1.2)
            if scenario == "batch_backup" and n % period == 0:
                multiplier *= rng.uniform(5, 32)
            if scenario == "busy_idle" and n % 2:
                channel = "other0"
            if scenario == "rolling_jump" and not n:
                multiplier *= rng.uniform(6, 24)
                target = "baseline"
            sample(n * 5000, channel, rate * multiplier)
    elif scenario in ("csv_with_retries", "same_tool_different_target", "overlapping_jobs"):
        for n in range(rng.randint(1, 4)):
            put(rng.randint(1, 120_000), "request", job, host=host)
        if scenario == "overlapping_jobs":
            put(lag, "file", path, host=host, sha256=digest("a"))
            put(0, "request", job, host=host)
            target = "link_host"
        elif scenario == "csv_with_retries":
            put(0, "file", path, host=host, sha256=digest("a"))
            target = "link_host"
        else:
            put(0, "request", job, host="updates.invalid")
            target = "destination"
    elif scenario in ("frequent_app", "prior_connection"):
        for n in range(1, rng.randint(3, 7)):
            put(n * 15000, "socket", "TCP", ip=addr, app=rng.choice([None, app]))
        put(lag, "socket", "TCP", ip=addr, app=app)
        put(0, "socket", "TCP", ip=addr, app=app if scenario == "frequent_app" else "Other")
        if scenario == "prior_connection":
            target = "applications"
    elif scenario == "stale_replaced_file":
        put(lag, "file", path, sha256=digest("a"), host=host)
        put(lag // 2, "file", path, sha256=digest("b"))
        put(0, "request", job, host=host)
        target = "link_host"  # Review the historical reference, retaining the old revision.
    elif scenario == "competing_retry":
        put(lag, "request", job, host=host)
        put(lag // 2, "file", path, sha256=digest("a"), host=host)
        put(0, "request", job, host=host)
        target = "link_host"
    elif scenario == "split_transfer":
        for n in range(6):
            sample((n+1) * 15000, interface, 2_000_000 if n % 2 else 50_000)
        sample(0, interface, 2_000_000)
    elif scenario == "app_restart":
        put(lag, "socket", "TCP", ip=addr, app=app)
        put(lag // 2, "socket", "TCP", ip=addr, app=None)
        put(0, "socket", "TCP", ip=addr, app=app)
    elif scenario == "new_port":
        put(lag, "socket", "TCP", ip=addr, app=app)
        put(0, "socket", "TCP", ip=addr, app=app)
        events[-1]["subject"] = addr + ":993"
    elif scenario == "import_storm":
        for n in range(22):
            put(20000 - n*500, "file", path + f".{n}", sha256=digest(str(n)))
        put(0, "file", path, sha256=digest("21"))
        target = "file_history"
    elif scenario in ("same_content", "path_updated", "routine_file", "digest_missing", "host_in_file"):
        if scenario == "same_content":
            put(lag, "file", path + ".bak", sha256=digest("a"))
            target = "file_history"
        elif scenario == "path_updated":
            put(lag, "file", path, sha256=digest("b"))
            target = "file_history"
        elif scenario == "host_in_file":
            target = "destination"
        elif scenario == "routine_file":
            put(lag, "file", path + ".bak", sha256=digest("b"))
        put(0, "file", path, sha256=None if scenario == "digest_missing" else digest("a"),
            host=host if scenario == "host_in_file" else None)
    elif scenario in ("request_after_file", "file_after_request", "unrelated_host",
                      "expired_link", "new_host", "retry", "request_gap", "delayed_record"):
        if scenario == "file_after_request":
            put(lag, "request", job, host=host)
            put(0, "file", path, host=host, sha256=digest("a"))
            target = "link_host"
        else:
            if scenario == "retry":
                put(lag, "request", job, host=host)
                target = "review_job"
            elif scenario == "request_gap":
                put(lag, "gap", "requests")
                target = "review_job"
            else:
                target = "destination"
                if scenario != "new_host":
                    if scenario == "expired_link":
                        lag = rng.randint(600_001, 3_599_999)
                    if scenario == "delayed_record":
                        # A newer event has already arrived. The older focus must not use it.
                        lag = -rng.randint(1, 5000)
                    put(lag, "file", path, host="other.invalid" if scenario == "unrelated_host"
                        else host, sha256=digest("a"))
                    if scenario == "request_after_file":
                        target = "link_host"
            put(0, "request", job, host=None if scenario == "request_gap" else host)
    elif scenario in ("known_service", "new_destination", "changed_app", "unknown_owner"):
        put(lag, "socket", "TCP", ip=addr if scenario != "new_destination" else "2001:db8::ff",
            app=app if scenario != "changed_app" else "Updater")
        put(0, "socket", "TCP", ip=addr, app=app if scenario != "unknown_owner" else None)
        if scenario in ("changed_app", "unknown_owner"):
            target = "applications"
        if scenario == "new_destination":
            target = "destination"
    elif scenario in ("rate_jump", "typical_transfer", "cold_start",
                      "interface_switch", "counter_gap"):
        rate = 10**rng.uniform(3, 6.3)
        if scenario != "cold_start":
            for j in range(rng.randint(3, 6)):
                sample(15000 * (j+1), "other0" if scenario == "interface_switch"
                       else interface, rate * rng.uniform(.75, 1.25))
        if scenario == "counter_gap":
            put(5000, "gap", interface)
        if scenario == "rate_jump":
            target = "baseline"
        sample(0, interface, rate * (rng.uniform(5, 30) if scenario in (
            "rate_jump", "interface_switch", "counter_gap") else rng.uniform(.6, 1.6)))
    elif scenario == "removal":
        put(lag, "file", path, sha256=digest("a"))
        put(0, "removed", path)
    elif rng.randrange(2):
        put(0, "lookup", "Hash lookup for observation 1", sha256=digest("a"))
    else:
        put(0, "gap", "coverage")

    events = sorted(events[:-1], key=lambda e: e["at_ms"]) + events[-1:]
    for i, row in enumerate(events):
        row["id"] = i+1
    return dict(split=split, source=source, scenario=scenario, observations=events,
                desired_action=target)
