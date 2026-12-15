#!/usr/bin/env python3
"""Fleetworks Component Readiness Evidence Kit checker.

Validates a release-candidate evidence ledger against gates.json and prints
the 11-component readiness table and minimum score.

Exit codes:
  0  All mandatory checks pass with valid evidence and blockers are cleared.
  1  Well-formed ledger, but incomplete or blocked.
  2  Malformed input (missing/invalid JSON, schema violation, invalid SHA/status).
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Any

VALID_STATUSES = frozenset({"pass", "fail", "blocked", "unknown"})
SHA_RE = re.compile(r"^[0-9a-f]{40}$")
DEFAULT_GATES_PATH = Path(__file__).resolve().parent / "gates.json"
REQUIRED_PASS_FIELDS = ("revision", "reviewer", "report", "actual")


class MalformedInputError(ValueError):
    """Raised when the gates definition or ledger violates the input schema."""


@dataclass(frozen=True)
class GateSpec:
    id: str
    points: int
    mandatory: bool
    evidence_required: str


@dataclass(frozen=True)
class ComponentSpec:
    id: str
    name: str
    priority: str
    gates: tuple[GateSpec, ...]


@dataclass(frozen=True)
class GateResult:
    spec: GateSpec
    status: str
    awarded: int
    issues: tuple[str, ...]


@dataclass(frozen=True)
class ComponentResult:
    spec: ComponentSpec
    mandatory_score: int
    mandatory_max: int
    extension_score: int
    extension_max: int
    total_score: int
    mandatory_passed: bool
    extension_status: str
    gate_results: tuple[GateResult, ...]


@dataclass(frozen=True)
class Evaluation:
    revision: str
    blockers_reviewed: bool
    blockers: tuple[str, ...]
    components: tuple[ComponentResult, ...]
    minimum_score: int
    lowest_components: tuple[str, ...]
    threshold: int
    problems: tuple[str, ...]
    extension_warnings: tuple[str, ...]
    passed: bool


def _load_json(path: Path, label: str) -> Any:
    try:
        raw = path.read_text(encoding="utf-8")
    except OSError as exc:
        raise MalformedInputError(f"Cannot read {label} '{path}': {exc}") from exc
    try:
        return json.loads(raw)
    except json.JSONDecodeError as exc:
        raise MalformedInputError(f"Invalid JSON in {label} '{path}': {exc}") from exc


def load_gates(path: Path = DEFAULT_GATES_PATH) -> tuple[int, tuple[ComponentSpec, ...]]:
    data = _load_json(path, "gates file")
    if not isinstance(data, dict):
        raise MalformedInputError("gates.json root must be a JSON object")

    threshold = data.get("release_threshold", 90)
    if not isinstance(threshold, int) or isinstance(threshold, bool) or threshold < 0 or threshold > 100:
        raise MalformedInputError("gates.json 'release_threshold' must be an integer 0..100")

    raw_components = data.get("components")
    if not isinstance(raw_components, list) or not raw_components:
        raise MalformedInputError("gates.json 'components' must be a non-empty list")

    components: list[ComponentSpec] = []
    seen_components: set[str] = set()
    seen_gates: set[str] = set()

    for idx, comp in enumerate(raw_components):
        if not isinstance(comp, dict):
            raise MalformedInputError(f"gates.json component[{idx}] must be an object")
        cid = comp.get("id")
        name = comp.get("name")
        priority = comp.get("priority")
        raw_gates = comp.get("gates")
        if not isinstance(cid, str) or not cid.strip():
            raise MalformedInputError(f"gates.json component[{idx}].id must be a non-empty string")
        if cid in seen_components:
            raise MalformedInputError(f"Duplicate component id '{cid}' in gates.json")
        seen_components.add(cid)
        if not isinstance(name, str) or not name.strip():
            raise MalformedInputError(f"gates.json component '{cid}' must have a non-empty name")
        if not isinstance(priority, str) or not priority.strip():
            raise MalformedInputError(f"gates.json component '{cid}' must have a non-empty priority")
        if not isinstance(raw_gates, list) or not raw_gates:
            raise MalformedInputError(f"gates.json component '{cid}' must have a non-empty gates list")

        gate_specs: list[GateSpec] = []
        for g_idx, gate in enumerate(raw_gates):
            if not isinstance(gate, dict):
                raise MalformedInputError(f"gates.json component '{cid}' gate[{g_idx}] must be an object")
            gid = gate.get("id")
            points = gate.get("points")
            mandatory = gate.get("mandatory")
            evidence = gate.get("evidence_required", "")
            if not isinstance(gid, str) or not gid.strip():
                raise MalformedInputError(f"gates.json gate id must be a non-empty string in '{cid}'")
            if gid in seen_gates:
                raise MalformedInputError(f"Duplicate gate id '{gid}' in gates.json")
            seen_gates.add(gid)
            if not isinstance(points, int) or isinstance(points, bool) or points < 0:
                raise MalformedInputError(f"gates.json gate '{gid}' points must be a non-negative integer")
            if not isinstance(mandatory, bool):
                raise MalformedInputError(f"gates.json gate '{gid}' mandatory must be a boolean")
            if not isinstance(evidence, str):
                raise MalformedInputError(f"gates.json gate '{gid}' evidence_required must be a string")
            gate_specs.append(
                GateSpec(id=gid, points=points, mandatory=mandatory, evidence_required=evidence)
            )

        components.append(
            ComponentSpec(id=cid, name=name, priority=priority, gates=tuple(gate_specs))
        )

    return threshold, tuple(components)


def _format_blocker(item: Any, index: int) -> str:
    if isinstance(item, str):
        text = item.strip()
        if not text:
            raise MalformedInputError(f"blockers[{index}] must not be an empty string")
        return text
    if isinstance(item, dict):
        summary = item.get("summary") or item.get("title") or item.get("description")
        severity = item.get("severity")
        bid = item.get("id")
        if severity is not None and not isinstance(severity, str):
            raise MalformedInputError(f"blockers[{index}].severity must be a string")
        if bid is not None and not isinstance(bid, str):
            raise MalformedInputError(f"blockers[{index}].id must be a string")
        if not isinstance(summary, str) or not summary.strip():
            raise MalformedInputError(
                f"blockers[{index}] object must include a non-empty 'summary', 'title', or 'description'"
            )
        parts = []
        if bid and bid.strip():
            parts.append(bid.strip())
        if severity and severity.strip():
            parts.append(f"[{severity.strip()}]")
        parts.append(summary.strip())
        return " ".join(parts)
    raise MalformedInputError(f"blockers[{index}] must be a string or object")


def evaluate_ledger(
    ledger_data: Any,
    components: tuple[ComponentSpec, ...],
    threshold: int = 90,
) -> Evaluation:
    if not isinstance(ledger_data, dict):
        raise MalformedInputError("Ledger root must be a JSON object")

    for required_key in ("revision", "blockers", "gates"):
        if required_key not in ledger_data:
            raise MalformedInputError(f"Ledger missing required top-level field '{required_key}'")

    revision = ledger_data["revision"]
    if not isinstance(revision, str):
        raise MalformedInputError("Ledger 'revision' must be a string (empty or 40-char lowercase Git SHA)")
    revision = revision.strip()
    if revision and not SHA_RE.match(revision):
        raise MalformedInputError(
            f"Ledger 'revision' must be a 40-character lowercase hex Git SHA (got '{revision}')"
        )

    blockers_reviewed = ledger_data.get("blockers_reviewed", True)
    if not isinstance(blockers_reviewed, bool):
        raise MalformedInputError("Ledger 'blockers_reviewed' must be a boolean when present")

    raw_blockers = ledger_data["blockers"]
    if not isinstance(raw_blockers, list):
        raise MalformedInputError("Ledger 'blockers' must be a JSON array")
    blockers = tuple(_format_blocker(item, idx) for idx, item in enumerate(raw_blockers))

    raw_gates = ledger_data["gates"]
    if not isinstance(raw_gates, dict):
        raise MalformedInputError("Ledger 'gates' must be a JSON object keyed by gate ID")

    expected_gate_ids = {gate.id for comp in components for gate in comp.gates}
    actual_gate_ids = set(raw_gates.keys())
    missing_gates = sorted(expected_gate_ids - actual_gate_ids)
    extra_gates = sorted(actual_gate_ids - expected_gate_ids)
    if missing_gates:
        raise MalformedInputError(f"Ledger missing required gate entries: {', '.join(missing_gates)}")
    if extra_gates:
        raise MalformedInputError(f"Ledger contains unknown gate entries: {', '.join(extra_gates)}")

    problems: list[str] = []
    extension_warnings: list[str] = []
    if not revision:
        problems.append("Candidate revision is not set (must be a 40-char lowercase Git SHA).")
    if not blockers_reviewed:
        problems.append("Blockers array has not been marked reviewed (blockers_reviewed is false).")
    if blockers:
        problems.append(f"{len(blockers)} unresolved critical/high blocker(s) recorded.")

    comp_results: list[ComponentResult] = []
    for comp in components:
        gate_results: list[GateResult] = []
        mandatory_score = 0
        mandatory_max = 0
        extension_score = 0
        extension_max = 0
        mandatory_passed = True
        extension_statuses: list[str] = []

        for gspec in comp.gates:
            entry = raw_gates[gspec.id]
            if not isinstance(entry, dict):
                raise MalformedInputError(f"Gate '{gspec.id}' entry must be a JSON object")

            status = entry.get("status")
            if not isinstance(status, str) or status not in VALID_STATUSES:
                raise MalformedInputError(
                    f"Gate '{gspec.id}' status must be one of {sorted(VALID_STATUSES)} (got {status!r})"
                )

            field_values: dict[str, str] = {}
            for field in REQUIRED_PASS_FIELDS:
                val = entry.get(field, "")
                if not isinstance(val, str):
                    raise MalformedInputError(f"Gate '{gspec.id}' field '{field}' must be a string")
                field_values[field] = val.strip()

            gate_rev = field_values["revision"]
            if gate_rev and not SHA_RE.match(gate_rev):
                raise MalformedInputError(
                    f"Gate '{gspec.id}' revision must be a 40-char lowercase Git SHA (got '{gate_rev}')"
                )

            gate_issues: list[str] = []
            awarded = 0

            if status == "pass":
                if not gate_rev:
                    gate_issues.append("missing revision")
                elif revision and gate_rev != revision:
                    gate_issues.append(f"revision mismatch ({gate_rev[:10]} != {revision[:10]})")
                elif not revision:
                    gate_issues.append("top-level candidate revision unset")

                for req_field in ("reviewer", "report", "actual"):
                    if not field_values[req_field]:
                        gate_issues.append(f"missing {req_field}")

                if not gate_issues:
                    awarded = gspec.points
                else:
                    problems.append(
                        f"{gspec.id}: marked pass but invalid/incomplete evidence ({', '.join(gate_issues)})"
                    )
            else:
                if gspec.mandatory:
                    problems.append(f"{gspec.id}: mandatory gate is {status}")
                elif status in ("fail", "blocked"):
                    extension_warnings.append(f"{gspec.id}: extension gate is {status}")

            if gspec.mandatory:
                mandatory_max += gspec.points
                mandatory_score += awarded
                if status != "pass" or gate_issues:
                    mandatory_passed = False
            else:
                extension_max += gspec.points
                extension_score += awarded
                extension_statuses.append(status)

            gate_results.append(
                GateResult(
                    spec=gspec,
                    status=status,
                    awarded=awarded,
                    issues=tuple(gate_issues),
                )
            )

        total_score = mandatory_score + extension_score
        ext_label = ",".join(extension_statuses) if extension_statuses else "none"
        comp_results.append(
            ComponentResult(
                spec=comp,
                mandatory_score=mandatory_score,
                mandatory_max=mandatory_max,
                extension_score=extension_score,
                extension_max=extension_max,
                total_score=total_score,
                mandatory_passed=mandatory_passed,
                extension_status=ext_label,
                gate_results=tuple(gate_results),
            )
        )

    minimum_score = min(c.total_score for c in comp_results)
    lowest_components = tuple(c.spec.id for c in comp_results if c.total_score == minimum_score)

    all_mandatory_passed = all(c.mandatory_passed for c in comp_results)
    passed = (
        bool(revision)
        and blockers_reviewed
        and len(blockers) == 0
        and all_mandatory_passed
        and not problems
        and minimum_score >= threshold
    )

    return Evaluation(
        revision=revision,
        blockers_reviewed=blockers_reviewed,
        blockers=blockers,
        components=tuple(comp_results),
        minimum_score=minimum_score,
        lowest_components=lowest_components,
        threshold=threshold,
        problems=tuple(problems),
        extension_warnings=tuple(extension_warnings),
        passed=passed,
    )


def format_report(evaluation: Evaluation) -> str:
    lines: list[str] = []
    rev_display = evaluation.revision if evaluation.revision else "<unset>"
    lines.append(f"Fleetworks Readiness Check — revision: {rev_display}")
    lines.append("")
    header = (
        f"{'Comp':<5} {'Component':<28} {'Pri':<4} "
        f"{'Mandatory':>9} {'Ext':>14} {'Score':>7} {'Gates (1..5 | 6)'}"
    )
    lines.append(header)
    lines.append("-" * len(header))

    status_char = {"pass": "P", "fail": "F", "blocked": "B", "unknown": "?"}
    for comp in evaluation.components:
        mand_codes = []
        ext_codes = []
        for gr in comp.gate_results:
            code = "!" if (gr.status == "pass" and gr.issues) else status_char[gr.status]
            if gr.spec.mandatory:
                mand_codes.append(code)
            else:
                ext_codes.append(code)
        gate_strip = f"{''.join(mand_codes)} | {''.join(ext_codes)}"
        mand_str = f"{comp.mandatory_score}/{comp.mandatory_max}"
        ext_str = f"{comp.extension_score}/{comp.extension_max} ({comp.extension_status})"
        score_str = f"{comp.total_score}/100"
        lines.append(
            f"{comp.spec.id:<5} {comp.spec.name:<28} {comp.spec.priority:<4} "
            f"{mand_str:>9} {ext_str:>14} {score_str:>7} {gate_strip}"
        )

    lines.append("")
    lowest = ", ".join(evaluation.lowest_components)
    lines.append(
        f"Minimum component score: {evaluation.minimum_score}/100 "
        f"(lowest: {lowest}; target >= {evaluation.threshold})"
    )
    blockers_state = "reviewed" if evaluation.blockers_reviewed else "unreviewed"
    lines.append(f"Blockers ({blockers_state}): {len(evaluation.blockers)}")
    for b in evaluation.blockers:
        lines.append(f"  - {b}")

    if evaluation.extension_warnings:
        lines.append("Extension notices (non-blocking unless critical/high blocker recorded):")
        for warn in evaluation.extension_warnings:
            lines.append(f"  - {warn}")

    if evaluation.passed:
        lines.append("Verdict: PASS (all mandatory gates passed and blockers cleared)")
    else:
        lines.append("Verdict: INCOMPLETE / BLOCKED")
        if evaluation.problems:
            lines.append("Blocking reasons:")
            for prob in evaluation.problems[:25]:
                lines.append(f"  - {prob}")
            remaining = len(evaluation.problems) - 25
            if remaining > 0:
                lines.append(f"  - ... and {remaining} more")

    return "\n".join(lines)


def evaluation_to_dict(evaluation: Evaluation) -> dict[str, Any]:
    return {
        "revision": evaluation.revision,
        "passed": evaluation.passed,
        "minimum_score": evaluation.minimum_score,
        "lowest_components": list(evaluation.lowest_components),
        "threshold": evaluation.threshold,
        "blockers_reviewed": evaluation.blockers_reviewed,
        "blockers": list(evaluation.blockers),
        "problems": list(evaluation.problems),
        "extension_warnings": list(evaluation.extension_warnings),
        "components": [
            {
                "id": c.spec.id,
                "name": c.spec.name,
                "priority": c.spec.priority,
                "mandatory_score": c.mandatory_score,
                "mandatory_max": c.mandatory_max,
                "extension_score": c.extension_score,
                "extension_max": c.extension_max,
                "total_score": c.total_score,
                "mandatory_passed": c.mandatory_passed,
                "extension_status": c.extension_status,
            }
            for c in evaluation.components
        ],
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Check a Fleetworks readiness evidence ledger against gates.json."
    )
    parser.add_argument("ledger", type=Path, help="Path to ledger.json")
    parser.add_argument(
        "--gates",
        type=Path,
        default=DEFAULT_GATES_PATH,
        help="Path to gates.json (default: sibling gates.json)",
    )
    parser.add_argument(
        "--json",
        action="store_true",
        help="Emit machine-readable JSON summary instead of text table",
    )
    args = parser.parse_args(argv)

    try:
        threshold, components = load_gates(args.gates)
        ledger_data = _load_json(args.ledger, "ledger file")
        evaluation = evaluate_ledger(ledger_data, components, threshold=threshold)
    except MalformedInputError as exc:
        print(f"ERROR (malformed input): {exc}", file=sys.stderr)
        return 2

    if args.json:
        print(json.dumps(evaluation_to_dict(evaluation), indent=2))
    else:
        print(format_report(evaluation))

    return 0 if evaluation.passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
