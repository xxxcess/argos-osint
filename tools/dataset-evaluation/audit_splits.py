#!/usr/bin/env python3
"""Audit source, entity, time-period, and device-session cluster hashes across dev and sealed panels.

Supports both Dataset Studio (`qualification-v2` / dev manifest JSON) and Vigil
(`holdout_v2` JSON/JSONL or run directories) formats. Exits non-zero on any
cross-split leak/overlap or within-sealed integrity violation.
"""

from __future__ import annotations

import argparse
from collections import defaultdict
import hashlib
import json
from pathlib import Path
import re
import sys

DIMENSIONS = ("source", "entity", "time_period", "device_session")
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")


def normalize_hash(dimension: str, value: object) -> str | None:
    """Return a canonical 64-hex SHA-256 cluster hash for a non-empty identifier."""
    if value is None or isinstance(value, bool):
        return None
    if isinstance(value, (int, float)):
        raw = str(value).strip()
    elif isinstance(value, str):
        raw = value.strip()
    else:
        raw = json.dumps(value, sort_keys=True, separators=(",", ":"))
    if not raw:
        return None
    lowered = raw.lower()
    if SHA256_RE.fullmatch(lowered):
        return lowered
    canonical = " ".join(lowered.split())
    return hashlib.sha256(f"{dimension}:{canonical}".encode("utf-8")).hexdigest()


def _iter_values(value: object):
    if value is None:
        return
    if isinstance(value, (list, tuple, set)):
        for item in value:
            yield from _iter_values(item)
    else:
        yield value


def _add_hashes(
    buckets: dict[str, dict[str, list[dict[str, str]]]],
    dimension: str,
    values: object,
    *,
    path_label: str,
    record_id: str,
    field: str,
) -> None:
    for item in _iter_values(values):
        digest = normalize_hash(dimension, item)
        if digest is None:
            continue
        buckets[dimension][digest].append({
            "path": path_label,
            "record_id": record_id,
            "field": field,
        })


def _extract_time_period(record: dict) -> list[object]:
    values: list[object] = []
    for key in (
        "time_period",
        "time_periods",
        "time_period_hash",
        "time_period_hashes",
        "time_window",
        "time_cluster",
        "time_clusters",
        "date_range",
        "period",
        "window_id",
    ):
        if key in record and record[key] is not None:
            values.append(record[key])
    return values


def _extract_entities(record: dict) -> list[object]:
    values: list[object] = []
    for key in (
        "entity",
        "entities",
        "entity_id",
        "entity_ids",
        "entity_cluster",
        "entity_clusters",
        "entity_hash",
        "entity_hashes",
        "cluster",
        "clusters",
        "host",
        "hosts",
        "host_id",
        "host_hash",
    ):
        if key in record and record[key] is not None:
            values.append(record[key])
    return values


def _extract_device_sessions(record: dict) -> list[object]:
    values: list[object] = []
    for key in (
        "device_session",
        "device_sessions",
        "device_session_hash",
        "device_session_hashes",
        "session_id",
        "session_ids",
        "session_hash",
        "device_id",
        "device_ids",
        "device_hash",
        "template_id",
        "template_ids",
    ):
        if key in record and record[key] is not None:
            values.append(record[key])
    return values


def _extract_sources(record: dict) -> list[object]:
    values: list[object] = []
    for key in (
        "source",
        "sources",
        "source_id",
        "source_ids",
        "source_hash",
        "source_hashes",
        "source_sha256",
        "original_sha256",
        "input_sha256",
        "sha256",
        "url",
        "snapshot",
        "family",
        "source_family",
    ):
        if key in record and record[key] is not None and not isinstance(record[key], dict):
            values.append(record[key])
    return values


def _detect_format(path: Path, data: object, requested_format: str) -> str:
    if requested_format != "auto":
        return requested_format
    if isinstance(data, list):
        if data and isinstance(data[0], dict) and (
            "case_id" in data[0] or "template_id" in data[0] or "evidence_arrivals" in data[0]
        ):
            return "vigil"
        return "studio"
    if isinstance(data, dict):
        schema = str(data.get("schema", ""))
        if "watch" in schema or "vigil" in schema:
            return "vigil"
        if "qualification" in schema or "datasets" in data or "development_only" in data or "cases" in data:
            return "studio"
        if "case_id" in data or "template_id" in data or "session_id" in data:
            return "vigil"
    if path.suffix.lower() == ".jsonl":
        return "vigil"
    return "studio"


def _load_input_records(path: Path) -> tuple[str, object]:
    """Load a JSON file, JSONL file, or Vigil run directory containing cases.jsonl."""
    if path.is_dir():
        cases_jsonl = path / "cases.jsonl"
        if cases_jsonl.is_file():
            path = cases_jsonl
        else:
            raise ValueError(f"Directory {path} does not contain cases.jsonl")
    raw = path.read_text(encoding="utf-8")
    stripped = raw.strip()
    if not stripped:
        raise ValueError(f"Input file {path} is empty")
    if path.suffix.lower() == ".jsonl":
        rows = [json.loads(line) for line in raw.splitlines() if line.strip()]
        return str(path), rows
    try:
        return str(path), json.loads(stripped)
    except json.JSONDecodeError:
        rows = [json.loads(line) for line in raw.splitlines() if line.strip()]
        return str(path), rows


def _ingest_studio(
    data: object,
    *,
    path_label: str,
    split_role: str,
    buckets: dict[str, dict[str, list[dict[str, str]]]],
    integrity_errors: list[str],
) -> None:
    if isinstance(data, list):
        cases = data
        sources = {}
        datasets = {}
        dev_only = {}
    elif isinstance(data, dict):
        cases = data.get("cases") or []
        sources = data.get("sources") or {}
        datasets = data.get("datasets") or {}
        dev_only = data.get("development_only") or {}
    else:
        raise ValueError(f"Unsupported Studio payload in {path_label}")

    if isinstance(dev_only, dict):
        for key in ("manifest_sha256", "input_sha256"):
            if key in dev_only:
                _add_hashes(buckets, "source", dev_only[key],
                            path_label=path_label, record_id="development_only", field=key)

    if isinstance(datasets, dict):
        for ds_name, ds in datasets.items():
            if not isinstance(ds, dict):
                continue
            for key in ("sha256", "source_sha256", "source", "snapshot"):
                if key in ds:
                    _add_hashes(buckets, "source", ds[key],
                                path_label=path_label, record_id=str(ds_name), field=key)
            _add_hashes(buckets, "source", ds_name,
                        path_label=path_label, record_id=str(ds_name), field="dataset_name")
            _add_hashes(buckets, "entity", _extract_entities(ds),
                        path_label=path_label, record_id=str(ds_name), field="entity")
            _add_hashes(buckets, "time_period", _extract_time_period(ds),
                        path_label=path_label, record_id=str(ds_name), field="time_period")
            _add_hashes(buckets, "device_session", _extract_device_sessions(ds),
                        path_label=path_label, record_id=str(ds_name), field="device_session")

    if isinstance(sources, dict):
        for src_key, src in sources.items():
            if not isinstance(src, dict):
                _add_hashes(buckets, "source", src,
                            path_label=path_label, record_id=str(src_key), field="source")
                continue
            for key in ("url", "original_sha256", "source_sha256", "sha256"):
                if key in src:
                    _add_hashes(buckets, "source", src[key],
                                path_label=path_label, record_id=str(src_key), field=key)

    seen_case_ids: set[str] = set()
    for idx, case in enumerate(cases):
        if not isinstance(case, dict):
            integrity_errors.append(f"{path_label}: case #{idx} must be a JSON object")
            continue
        record_id = str(case.get("id") or case.get("case_id") or f"case-{idx}")
        if split_role == "sealed":
            if record_id in seen_case_ids:
                integrity_errors.append(f"{path_label}: duplicate sealed case id {record_id!r}")
            seen_case_ids.add(record_id)
            partition = case.get("partition")
            if partition is not None and partition != "sealed_test":
                integrity_errors.append(
                    f"{path_label}: sealed case {record_id!r} has non-sealed partition {partition!r}"
                )
        _add_hashes(buckets, "source", _extract_sources(case),
                    path_label=path_label, record_id=record_id, field="source")
        _add_hashes(buckets, "entity", _extract_entities(case),
                    path_label=path_label, record_id=record_id, field="entity")
        _add_hashes(buckets, "time_period", _extract_time_period(case),
                    path_label=path_label, record_id=record_id, field="time_period")
        _add_hashes(buckets, "device_session", _extract_device_sessions(case),
                    path_label=path_label, record_id=record_id, field="device_session")


def _ingest_vigil(
    data: object,
    *,
    path_label: str,
    split_role: str,
    buckets: dict[str, dict[str, list[dict[str, str]]]],
    integrity_errors: list[str],
) -> None:
    if isinstance(data, dict):
        if "cases" in data and isinstance(data["cases"], list):
            rows = data["cases"]
        else:
            rows = [data]
    elif isinstance(data, list):
        rows = data
    else:
        raise ValueError(f"Unsupported Vigil payload in {path_label}")

    seen_case_ids: set[str] = set()
    primary_sessions: set[str] = set()
    template_strata: dict[str, set[str]] = defaultdict(set)

    for idx, row in enumerate(rows):
        if not isinstance(row, dict):
            integrity_errors.append(f"{path_label}: row #{idx} must be a JSON object")
            continue
        record_id = str(row.get("case_id") or row.get("id") or f"row-{idx}")
        if split_role == "sealed":
            if record_id in seen_case_ids:
                integrity_errors.append(f"{path_label}: duplicate sealed Vigil case_id {record_id!r}")
            seen_case_ids.add(record_id)
            if row.get("panel") == "primary":
                session_id = row.get("session_id")
                if isinstance(session_id, str) and session_id:
                    if session_id in primary_sessions:
                        integrity_errors.append(
                            f"{path_label}: Vigil session_id {session_id!r} appears in multiple primary cases"
                        )
                    primary_sessions.add(session_id)
                template_id = row.get("template_id")
                stratum = row.get("stratum")
                if isinstance(template_id, str) and template_id and isinstance(stratum, str) and stratum:
                    template_strata[template_id].add(stratum)

        _add_hashes(buckets, "source", _extract_sources(row),
                    path_label=path_label, record_id=record_id, field="source")
        _add_hashes(buckets, "entity", _extract_entities(row),
                    path_label=path_label, record_id=record_id, field="entity")
        _add_hashes(buckets, "time_period", _extract_time_period(row),
                    path_label=path_label, record_id=record_id, field="time_period")
        _add_hashes(buckets, "device_session", _extract_device_sessions(row),
                    path_label=path_label, record_id=record_id, field="device_session")

        # Also inspect nested focus and evidence_arrivals for entity/host/session/time/source fields.
        focus = row.get("focus")
        if isinstance(focus, dict):
            _add_hashes(buckets, "source", _extract_sources(focus),
                        path_label=path_label, record_id=record_id, field="focus.source")
            _add_hashes(buckets, "entity", _extract_entities(focus),
                        path_label=path_label, record_id=record_id, field="focus.entity")
            _add_hashes(buckets, "time_period", _extract_time_period(focus),
                        path_label=path_label, record_id=record_id, field="focus.time_period")
            _add_hashes(buckets, "device_session", _extract_device_sessions(focus),
                        path_label=path_label, record_id=record_id, field="focus.device_session")

        arrivals = row.get("evidence_arrivals")
        if isinstance(arrivals, list):
            for arrival in arrivals:
                if not isinstance(arrival, dict):
                    continue
                _add_hashes(buckets, "source", _extract_sources(arrival),
                            path_label=path_label, record_id=record_id, field="arrival.source")
                _add_hashes(buckets, "entity", _extract_entities(arrival),
                            path_label=path_label, record_id=record_id, field="arrival.entity")
                _add_hashes(buckets, "time_period", _extract_time_period(arrival),
                            path_label=path_label, record_id=record_id, field="arrival.time_period")
                _add_hashes(buckets, "device_session", _extract_device_sessions(arrival),
                            path_label=path_label, record_id=record_id, field="arrival.device_session")

    if split_role == "sealed":
        for template_id, strata in sorted(template_strata.items()):
            if len(strata) > 1:
                integrity_errors.append(
                    f"{path_label}: Vigil template_id {template_id!r} spans multiple strata: {sorted(strata)}"
                )


def audit_splits(
    dev_paths: list[Path],
    sealed_paths: list[Path],
    *,
    panel_format: str = "auto",
) -> dict[str, object]:
    """Audit source, entity, time-period, and device-session cluster hashes across dev and sealed splits."""
    if not dev_paths or not sealed_paths:
        raise ValueError("Both --dev and --sealed inputs are required")
    if panel_format not in ("auto", "studio", "vigil"):
        raise ValueError(f"Unsupported format: {panel_format!r}")

    dev_buckets: dict[str, dict[str, list[dict[str, str]]]] = {
        dim: defaultdict(list) for dim in DIMENSIONS
    }
    sealed_buckets: dict[str, dict[str, list[dict[str, str]]]] = {
        dim: defaultdict(list) for dim in DIMENSIONS
    }
    integrity_errors: list[str] = []
    dev_loaded: list[str] = []
    sealed_loaded: list[str] = []

    for split_role, paths, buckets, loaded in (
        ("dev", dev_paths, dev_buckets, dev_loaded),
        ("sealed", sealed_paths, sealed_buckets, sealed_loaded),
    ):
        for raw_path in paths:
            path = Path(raw_path)
            path_label, data = _load_input_records(path)
            loaded.append(path_label)
            fmt = _detect_format(Path(path_label), data, panel_format)
            if fmt == "studio":
                _ingest_studio(data, path_label=path_label, split_role=split_role,
                               buckets=buckets, integrity_errors=integrity_errors)
            elif fmt == "vigil":
                _ingest_vigil(data, path_label=path_label, split_role=split_role,
                              buckets=buckets, integrity_errors=integrity_errors)
            else:
                raise ValueError(f"Unsupported format {fmt!r} for {path_label}")

    leaks: list[dict[str, object]] = []
    summary: dict[str, dict[str, int]] = {}
    for dim in DIMENSIONS:
        overlaps = sorted(set(dev_buckets[dim]) & set(sealed_buckets[dim]))
        summary[dim] = {
            "dev_hashes": len(dev_buckets[dim]),
            "sealed_hashes": len(sealed_buckets[dim]),
            "overlaps": len(overlaps),
        }
        for digest in overlaps:
            leaks.append({
                "dimension": dim,
                "cluster_hash": digest,
                "dev": dev_buckets[dim][digest],
                "sealed": sealed_buckets[dim][digest],
            })

    passed = not leaks and not integrity_errors
    return {
        "schema": "fleetworks-split-audit-v1",
        "passed": passed,
        "leak_count": len(leaks),
        "dev_inputs": dev_loaded,
        "sealed_inputs": sealed_loaded,
        "summary": summary,
        "leaks": leaks,
        "integrity_errors": integrity_errors,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dev", nargs="+", type=Path, required=True,
                        help="One or more development manifest/panel JSON or JSONL paths")
    parser.add_argument("--sealed", nargs="+", type=Path, required=True,
                        help="One or more sealed panel JSON, JSONL, or Vigil run directory paths")
    parser.add_argument("--format", dest="panel_format", choices=("auto", "studio", "vigil"), default="auto",
                        help="Panel format override (default: auto-detect per file)")
    parser.add_argument("--output", type=Path, help="Optional path to write the JSON audit report")
    args = parser.parse_args(argv)
    try:
        report = audit_splits(args.dev, args.sealed, panel_format=args.panel_format)
    except (OSError, ValueError, json.JSONDecodeError) as error:
        print(f"audit-splits: {error}", file=sys.stderr)
        return 2
    rendered = json.dumps(report, indent=2, sort_keys=True, allow_nan=False) + "\n"
    if args.output is not None:
        args.output.write_text(rendered, encoding="utf-8")
    print(rendered, end="", flush=True)
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
