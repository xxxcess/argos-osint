"""Versioned, expiring, scope-cleared bounded past-only summary for Vigil.

Mirrors `crates/fleetworks-vigil-runtime/src/watch/model/summary.rs` so offline trainer
comparisons and native runtime diagnostics share identical causal semantics,
memory caps, key expiration, scope clearing, and feature scaling.
"""

from collections import deque
import math

SUMMARY_SCHEMA = "watch-past-summary-v1"
SUMMARY_VERSION = 1

RETENTION_WINDOW_MS = 3_600_000
LINK_WINDOW_MS = 600_000
SHORT_WINDOW_MS = 60_000
BURST_WINDOW_MS = 15_000

MAX_FILE_HOSTS = 16
MAX_JOB_HOSTS = 32
MAX_RECORDS_PER_KEY = 16
MAX_GAP_RECORDS = 16

SUMMARY_FEATURES = (
    "same_tool_host_requests_15s",
    "same_tool_host_requests_60s",
    "closest_same_tool_host_age",
    "mean_same_tool_host_interval",
    "matching_file_request_pairs_10m",
    "closest_matching_file_request_age",
    "same_tool_other_host_requests_10m",
    "retained_gaps",
)


def _normalized_host(value):
    if not value:
        return None
    cleaned = value.rstrip(".").lower()
    return cleaned or None


def _nonempty(value):
    return value if value else None


def _is_causal_past(event, focus):
    if focus.get("id", 0) != 0 and event.get("id", 0) >= focus["id"]:
        return False
    age = focus["at_ms"] - event["at_ms"]
    return 0 <= age <= RETENTION_WINDOW_MS


def _causal_age(point_id, point_at_ms, focus, max_age_ms):
    if focus.get("id", 0) != 0 and point_id >= focus["id"]:
        return None
    age = focus["at_ms"] - point_at_ms
    if 0 <= age <= max_age_ms:
        return age
    return None


def _scaled_count(count):
    return math.log2(1 + count) / math.log2(33)


def _scaled_age_ms(age_ms):
    return math.log2(1 + age_ms / 1000.0) / 12.0


def _scaled_min_age(ages):
    return _scaled_age_ms(min(ages)) if ages else 0.0


def _scaled_spacing(ages):
    if len(ages) < 2:
        return 0.0
    return _scaled_age_ms((max(ages) - min(ages)) / (len(ages) - 1))


class _KeyBucket:
    __slots__ = ("points", "last_seen_at_ms", "last_seen_id")

    def __init__(self):
        self.points = deque(maxlen=MAX_RECORDS_PER_KEY)
        self.last_seen_at_ms = 0
        self.last_seen_id = 0

    def push(self, point_id, at_ms):
        self.points.append((point_id, at_ms))
        if at_ms > self.last_seen_at_ms or (
            at_ms == self.last_seen_at_ms and point_id > self.last_seen_id
        ):
            self.last_seen_at_ms = at_ms
            self.last_seen_id = point_id

    def expire(self, now_ms):
        kept = [
            (pid, ts)
            for pid, ts in self.points
            if now_ms < ts or (now_ms - ts) <= RETENTION_WINDOW_MS
        ]
        self.points = deque(kept, maxlen=MAX_RECORDS_PER_KEY)
        if not self.points:
            return False
        latest_ts, latest_id = max((ts, pid) for pid, ts in self.points)
        self.last_seen_at_ms = latest_ts
        self.last_seen_id = latest_id
        return True


def _evict_oldest_key(mapping):
    oldest_key = min(
        mapping,
        key=lambda k: (mapping[k].last_seen_at_ms, mapping[k].last_seen_id, k),
    )
    del mapping[oldest_key]


class BoundedPastSummary:
    """Versioned, expiring, scope-cleared bounded past-only summary."""

    def __init__(self, scope_id="default", epoch=0):
        self.version = SUMMARY_VERSION
        self.scope_id = scope_id
        self.epoch = epoch
        self.file_hosts = {}
        self.job_hosts = {}
        self.gaps = deque(maxlen=MAX_GAP_RECORDS)
        self.evicted_keys = 0

    @classmethod
    def from_history(cls, events, scope_id="default", epoch=0):
        focus = events[-1]
        summary = cls(scope_id=scope_id, epoch=epoch)
        # Every accepted point lies in the same retention window. In order,
        # none can expire or displace a bucket's newest timestamp/id. Once
        # ordering breaks, use normal streaming expiry for the rest of the replay.
        previous = (0, 0)
        for event in events[:-1]:
            if not _is_causal_past(event, focus):
                continue
            order = (event["at_ms"], event.get("id", 0))
            if previous is not None and order >= previous:
                summary._retain(event)
                previous = order
            else:
                summary.observe(event)
                previous = None
        summary.expire(focus["at_ms"])
        return summary

    def __len__(self):
        return len(self.file_hosts) + len(self.job_hosts)

    def is_empty(self):
        return not self.file_hosts and not self.job_hosts and not self.gaps

    def reconcile_version(self, expected_version):
        if self.version != expected_version or expected_version != SUMMARY_VERSION:
            self.clear()
            self.version = SUMMARY_VERSION
            return False
        return True

    def set_scope(self, scope_id, epoch):
        if self.scope_id == scope_id and self.epoch == epoch:
            return False
        self.clear()
        self.scope_id = scope_id
        self.epoch = epoch
        return True

    def clear(self):
        self.file_hosts.clear()
        self.job_hosts.clear()
        self.gaps.clear()
        self.evicted_keys = 0

    def expire(self, now_ms):
        for key in list(self.file_hosts):
            if not self.file_hosts[key].expire(now_ms):
                del self.file_hosts[key]
        for key in list(self.job_hosts):
            if not self.job_hosts[key].expire(now_ms):
                del self.job_hosts[key]
        self.gaps = deque(
            (
                (pid, ts)
                for pid, ts in self.gaps
                if now_ms < ts or (now_ms - ts) <= RETENTION_WINDOW_MS
            ),
            maxlen=MAX_GAP_RECORDS,
        )

    def observe(self, event):
        self.expire(event["at_ms"])
        self._retain(event)

    def _retain(self, event):
        at_ms = event["at_ms"]
        pid = event.get("id", 0)
        kind = event["kind"]
        if kind == "gap":
            self.gaps.append((pid, at_ms))
        elif kind == "file":
            host = _normalized_host(event.get("host"))
            if host is not None:
                if host not in self.file_hosts and len(self.file_hosts) >= MAX_FILE_HOSTS:
                    _evict_oldest_key(self.file_hosts)
                    self.evicted_keys += 1
                self.file_hosts.setdefault(host, _KeyBucket()).push(pid, at_ms)
        elif kind == "request":
            host = _normalized_host(event.get("host"))
            if host is not None:
                key = (event["subject"], _nonempty(event.get("job_id")) or "", host)
                if key not in self.job_hosts and len(self.job_hosts) >= MAX_JOB_HOSTS:
                    _evict_oldest_key(self.job_hosts)
                    self.evicted_keys += 1
                self.job_hosts.setdefault(key, _KeyBucket()).push(pid, at_ms)

    def features_for(self, focus):
        focus_host = _normalized_host(focus.get("host"))
        focus_job = _nonempty(focus.get("job_id")) or ""
        focus_kind = focus["kind"]
        focus_subject = focus["subject"]

        same_ages = []
        cross_kind_ages = []
        competing_other_host = 0

        if focus_host is not None:
            if focus_kind == "request":
                key = (focus_subject, focus_job, focus_host)
                bucket = self.job_hosts.get(key)
                if bucket is not None:
                    for pid, ts in bucket.points:
                        age = _causal_age(pid, ts, focus, RETENTION_WINDOW_MS)
                        if age is not None:
                            same_ages.append(age)
                file_bucket = self.file_hosts.get(focus_host)
                if file_bucket is not None:
                    for pid, ts in file_bucket.points:
                        age = _causal_age(pid, ts, focus, LINK_WINDOW_MS)
                        if age is not None:
                            cross_kind_ages.append(age)
                for (subj, job, host), bucket in self.job_hosts.items():
                    if subj == focus_subject and job == focus_job and host != focus_host:
                        for pid, ts in bucket.points:
                            if _causal_age(pid, ts, focus, LINK_WINDOW_MS) is not None:
                                competing_other_host += 1
            elif focus_kind == "file":
                for (_, _, host), bucket in self.job_hosts.items():
                    if host == focus_host:
                        for pid, ts in bucket.points:
                            age = _causal_age(pid, ts, focus, LINK_WINDOW_MS)
                            if age is not None:
                                cross_kind_ages.append(age)

        gap_count = sum(
            _causal_age(pid, ts, focus, RETENTION_WINDOW_MS) is not None
            for pid, ts in self.gaps
        )
        features = [
            _scaled_count(sum(age <= BURST_WINDOW_MS for age in same_ages)),
            _scaled_count(sum(age <= SHORT_WINDOW_MS for age in same_ages)),
            _scaled_min_age(same_ages),
            _scaled_spacing(same_ages),
            _scaled_count(len(cross_kind_ages)),
            _scaled_min_age(cross_kind_ages),
            _scaled_count(competing_other_host),
            _scaled_count(gap_count),
        ]
        metadata = dict(
            schema=SUMMARY_SCHEMA,
            version=self.version,
            cutoff_id=focus.get("id", 0),
            cutoff_at_ms=focus["at_ms"],
            active_file_hosts=len(self.file_hosts),
            active_job_hosts=len(self.job_hosts),
            observed_gaps=gap_count,
            evicted_keys=self.evicted_keys,
            has_matching_host_link=bool(cross_kind_ages),
            has_same_job_retry=bool(same_ages),
        )
        return features, metadata


def bounded_summary_features(events, scope_id="default", epoch=0):
    """Build a fresh causal bounded summary for `events` and return its 8 features."""
    summary = BoundedPastSummary.from_history(events, scope_id=scope_id, epoch=epoch)
    features, _ = summary.features_for(events[-1])
    return features
