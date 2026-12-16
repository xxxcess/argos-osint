#!/usr/bin/env python3
"""Audit source, entity, time-period, and device-session cluster hashes across dev and sealed panels.

Supports both Dataset Studio (`qualification-v2` / dev manifest JSON) and Vigil
(`holdout_v2` JSON/JSONL or run directories) formats. Exits non-zero on any
cross-split leak, missing case coverage, or within-sealed integrity violation.
"""

from __future__ import annotations

import argparse
from collections import defaultdict
import hashlib
import json
from pathlib import Path
import re
import sys

from evaluate import unique

DIMENSIONS = ("source", "entity", "time_period", "device_session")
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")


def normalize_hash(dimension: str, value: object) -> str | None:
    """Return a canonical 64-hex SHA-256 cluster hash for a non-empty identifier."""
    if value is None or isinstance(value, bool) or value == {}:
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
) -> bool:
    added = False
    for item in _iter_values(values):
        digest = normalize_hash(dimension, item)
        if digest is None:
            continue
        added = True
        buckets[dimension][digest].append({
            "path": path_label,
            "record_id": record_id,
            "field": field,
        })
    return added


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


def _audit_case(
    buckets: dict[str, dict[str, list[dict[str, str]]]],
    path_label: str,
    record_id: str,
    records: list[tuple[str, dict]],
    integrity_errors: list[str],
) -> None:
    # A Vigil case may distribute its identifiers across focus and arrivals.
    # Only count usable hashes from this case, including repeated group IDs.
    extractors = {
        "source": _extract_sources,
        "entity": _extract_entities,
        "time_period": _extract_time_period,
        "device_session": _extract_device_sessions,
    }
    missing = set(DIMENSIONS)
    for prefix, record in records:
        for dimension, extract in extractors.items():
            if _add_hashes(buckets, dimension, extract(record), path_label=path_label,
                           record_id=record_id, field=prefix + dimension):
                missing.discard(dimension)
        # Check for repeated templates without treating them as session identifiers.
        _add_hashes(buckets, "device_session", [record.get("template_id"), record.get("template_ids")],
                    path_label=path_label, record_id=record_id, field=prefix + "template_id")
    if missing:
        integrity_errors.append(
            f"{path_label}: case {record_id!r} missing split evidence for {', '.join(sorted(missing))}"
        )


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


def _load_input_records(path: Path) -> tuple[str, object, str]:
    """Load a JSON file, JSONL file, or Vigil run directory containing cases.jsonl."""
    if path.is_dir():
        cases_jsonl = path / "cases.jsonl"
        if cases_jsonl.is_file():
            path = cases_jsonl
        else:
            raise ValueError(f"Directory {path} does not contain cases.jsonl")
    payload = path.read_bytes()
    digest = hashlib.sha256(payload).hexdigest()
    raw = payload.decode("utf-8")
    stripped = raw.strip()
    if not stripped:
        raise ValueError(f"Input file {path} is empty")
    parse = json.JSONDecoder(object_pairs_hook=unique).decode
    if path.suffix.lower() == ".jsonl":
        rows = [parse(line) for line in raw.splitlines() if line.strip()]
        return str(path), rows, digest
    try:
        return str(path), parse(stripped), digest
    except json.JSONDecodeError:
        rows = [parse(line) for line in raw.splitlines() if line.strip()]
        return str(path), rows, digest


def _ingest_studio(
    data: object,
    *,
    path_label: str,
    split_role: str,
    buckets: dict[str, dict[str, list[dict[str, str]]]],
    integrity_errors: list[str],
    seen_sealed_cases: dict[str, str],
    sealed_input_clusters: dict[str, str],
    sealed_source_families: dict[str, str],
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
    if not isinstance(cases, list):
        raise ValueError(f"{path_label}: Studio cases must be a JSON array")

    # Development manifests may supplement a panel with dataset hashes alone.
    if not cases and (split_role == "sealed" or not (datasets or sources or dev_only)):
        integrity_errors.append(f"{path_label}: empty Studio panel")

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

    qualification_panel = (
        isinstance(data, dict) and data.get("schema") == "sampled-task-qualification-v2"
    )
    if qualification_panel and split_role == "sealed" and data.get("status") != "sealed":
        integrity_errors.append(f"{path_label}: Studio qualification panel is not sealed")
    for idx, case in enumerate(cases):
        if not isinstance(case, dict):
            integrity_errors.append(f"{path_label}: case #{idx} must be a JSON object")
            continue
        case_id = case.get("id")
        if not qualification_panel:
            case_id = str(case_id or case.get("case_id") or "")
        has_case_id = isinstance(case_id, str) and bool(case_id.strip())
        record_id = case_id if has_case_id else f"case-{idx}"
        if split_role == "sealed":
            if has_case_id:
                previous_path = seen_sealed_cases.get(record_id)
                if previous_path is not None:
                    integrity_errors.append(
                        f"{path_label}: duplicate sealed case id {record_id!r} first seen in {previous_path}"
                    )
                else:
                    seen_sealed_cases[record_id] = path_label
            elif qualification_panel:
                integrity_errors.append(f"{path_label}: record #{idx} missing sealed case id")
            partition = case.get("partition")
            if (qualification_panel or partition is not None) and partition != "sealed_test":
                integrity_errors.append(
                    f"{path_label}: sealed case {record_id!r} has non-sealed partition {partition!r}"
                )
            if qualification_panel:
                source = case.get("source")
                metadata = sources.get(source) if isinstance(sources, dict) and isinstance(source, str) else None
                digest = metadata.get("original_sha256") if isinstance(metadata, dict) else None
                family, cluster = case.get("family"), case.get("cluster")
                input_hash = case.get("input_sha256")
                if not isinstance(digest, str) or not SHA256_RE.fullmatch(digest):
                    integrity_errors.append(
                        f"{path_label}: sealed case {record_id!r} missing original source hash"
                    )
                elif not isinstance(family, str) or not family.strip():
                    integrity_errors.append(f"{path_label}: sealed case {record_id!r} missing source family")
                elif sealed_source_families.setdefault(digest, family) != family:
                    integrity_errors.append(
                        f"{path_label}: sealed case {record_id!r} assigns identical source bytes to multiple families"
                    )
                if not isinstance(input_hash, str) or not SHA256_RE.fullmatch(input_hash):
                    integrity_errors.append(f"{path_label}: sealed case {record_id!r} missing processed input hash")
                elif not isinstance(cluster, str) or not cluster.strip():
                    integrity_errors.append(f"{path_label}: sealed case {record_id!r} missing dependency cluster")
                elif sealed_input_clusters.setdefault(input_hash, cluster) != cluster:
                    integrity_errors.append(
                        f"{path_label}: sealed case {record_id!r} assigns identical input bytes to multiple clusters"
                    )
        _audit_case(buckets, path_label, record_id, [("", case)], integrity_errors)


def _ingest_vigil(
    data: object,
    *,
    path_label: str,
    split_role: str,
    buckets: dict[str, dict[str, list[dict[str, str]]]],
    integrity_errors: list[str],
    seen_sealed_cases: dict[str, str],
    primary_sessions: dict[str, str],
    template_strata: dict[str, str],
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

    if not rows:
        integrity_errors.append(f"{path_label}: empty Vigil panel")
    for idx, row in enumerate(rows):
        if not isinstance(row, dict):
            integrity_errors.append(f"{path_label}: row #{idx} must be a JSON object")
            continue
        case_id = row.get("case_id")
        has_case_id = isinstance(case_id, str) and bool(case_id.strip())
        record_id = case_id if has_case_id else str(row.get("id") or f"row-{idx}")
        if split_role == "sealed":
            if has_case_id:
                if record_id in seen_sealed_cases:
                    integrity_errors.append(
                        f"{path_label}: duplicate sealed Vigil case_id {record_id!r} first seen in "
                        f"{seen_sealed_cases[record_id]}"
                    )
                else:
                    seen_sealed_cases[record_id] = path_label
            else:
                integrity_errors.append(f"{path_label}: record #{idx} missing sealed Vigil case_id")
            panel = row.get("panel")
            if panel not in ("primary", "contract"):
                integrity_errors.append(f"{path_label}: sealed Vigil case {record_id!r} has invalid panel role")
            if panel == "primary":
                session_id = row.get("session_id")
                session_hash = normalize_hash("device_session", session_id) if isinstance(session_id, str) else None
                if session_hash is None:
                    integrity_errors.append(f"{path_label}: primary Vigil case {record_id!r} missing session_id")
                elif session_hash in primary_sessions:
                    integrity_errors.append(
                        f"{path_label}: Vigil session_id {session_id!r} appears in multiple primary cases, "
                        f"first seen in {primary_sessions[session_hash]}"
                    )
                else:
                    primary_sessions[session_hash] = path_label
                template_id = row.get("template_id")
                stratum = row.get("stratum")
                template_hash = normalize_hash("device_session", template_id) if isinstance(template_id, str) else None
                if template_hash is None or not isinstance(stratum, str) or not stratum.strip():
                    integrity_errors.append(f"{path_label}: primary Vigil case {record_id!r} missing template_id or stratum")
                elif template_strata.setdefault(template_hash, stratum) != stratum:
                    integrity_errors.append(f"{path_label}: Vigil template_id {template_id!r} spans multiple strata")

        records = [("", row)]
        focus = row.get("focus")
        if isinstance(focus, dict):
            records.append(("focus.", focus))
        arrivals = row.get("evidence_arrivals")
        if isinstance(arrivals, list):
            records.extend(("arrival.", arrival) for arrival in arrivals if isinstance(arrival, dict))
        _audit_case(buckets, path_label, record_id, records, integrity_errors)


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
    input_digests: dict[str, list[str]] = {"dev": [], "sealed": []}
    seen_sealed_studio_cases: dict[str, str] = {}
    sealed_studio_input_clusters: dict[str, str] = {}
    sealed_studio_source_families: dict[str, str] = {}
    seen_sealed_vigil_cases: dict[str, str] = {}
    sealed_vigil_primary_sessions: dict[str, str] = {}
    sealed_vigil_template_strata: dict[str, str] = {}

    for split_role, paths, buckets, loaded in (
        ("dev", dev_paths, dev_buckets, dev_loaded),
        ("sealed", sealed_paths, sealed_buckets, sealed_loaded),
    ):
        for raw_path in paths:
            path = Path(raw_path)
            path_label, data, digest = _load_input_records(path)
            loaded.append(path_label)
            input_digests[split_role].append(digest)
            fmt = _detect_format(Path(path_label), data, panel_format)
            if fmt == "studio":
                _ingest_studio(data, path_label=path_label, split_role=split_role,
                               buckets=buckets, integrity_errors=integrity_errors,
                               seen_sealed_cases=seen_sealed_studio_cases,
                               sealed_input_clusters=sealed_studio_input_clusters,
                               sealed_source_families=sealed_studio_source_families)
            elif fmt == "vigil":
                _ingest_vigil(data, path_label=path_label, split_role=split_role,
                              buckets=buckets, integrity_errors=integrity_errors,
                              seen_sealed_cases=seen_sealed_vigil_cases,
                              primary_sessions=sealed_vigil_primary_sessions,
                              template_strata=sealed_vigil_template_strata)
            else:
                raise ValueError(f"Unsupported format {fmt!r} for {path_label}")

        missing = [dim for dim in DIMENSIONS if not buckets[dim]]
        if missing:
            integrity_errors.append(f"{split_role} split missing evidence for {', '.join(missing)}")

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
        "receipt": {
            "schema": "fleetworks-split-audit-receipt-v1",
            "passed": passed,
            "format": panel_format,
            "input_sha256": input_digests,
            "summary": summary,
            "leak_count": len(leaks),
            "integrity_error_count": len(integrity_errors),
            "sealed_unique_case_ids": {
                "studio": len(seen_sealed_studio_cases),
                "vigil": len(seen_sealed_vigil_cases),
            },
            "sealed_unique_vigil_primary_sessions": len(sealed_vigil_primary_sessions),
        },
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
    parser.add_argument("--receipt-only", action="store_true",
                        help="Emit only input digests and aggregate audit counts")
    args = parser.parse_args(argv)
    try:
        report = audit_splits(args.dev, args.sealed, panel_format=args.panel_format)
    except (OSError, ValueError, json.JSONDecodeError) as error:
        message = "invalid or unreadable input" if args.receipt_only else str(error)
        print(f"audit-splits: {message}", file=sys.stderr)
        return 2
    rendered = json.dumps(report["receipt"] if args.receipt_only else report,
                          indent=2, sort_keys=True, allow_nan=False) + "\n"
    if args.output is not None:
        args.output.write_text(rendered, encoding="utf-8")
    print(rendered, end="", flush=True)
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
