"""Support check for a complete, integer-ordered binary categorical target.

The guard accepts counts only. The fixture adapter below is specific to the
hash-checked synthetic panel. Never use its reconstruction on another source.
"""

import math
from collections.abc import Sequence

Counts = tuple[tuple[int, int], tuple[int, int], tuple[int, int]]


def qualified(support: Counts | None) -> bool:
    """Apply the per-partition minima in analysis/oracle.rs, including MIN_CLASS."""
    return (
        isinstance(support, (list, tuple))
        and len(support) == 3
        and all(
            isinstance(pair, (list, tuple))
            and len(pair) == 2
            and all(type(value) is int and value >= 2 for value in pair)
            and sum(pair) >= minimum
            for pair, minimum in zip(support, (24, 8, 8), strict=True)
        )
    )


def split_support(rows: Sequence[tuple[int, str]]) -> Counts | None:
    """Count each class on a complete sequence of (order, categorical label).

    A missing cell, non-integer key, nonbinary target or boundary tie leaves
    this check inconclusive. No substitutions or random reshuffling.
    """
    if not isinstance(rows, Sequence) or len(rows) < 3:
        return None
    records = []
    for row in rows:
        if not isinstance(row, (list, tuple)) or len(row) != 2:
            return None
        order, label = row
        if type(order) is not int or not isinstance(label, str) or not label.strip():
            return None
        records.append((order, label.strip()))
    labels = sorted({label for _, label in records})
    if len(labels) != 2:
        return None
    # Numeric targets take a separate regression path in Studio.
    try:
        if all(math.isfinite(float(label)) for label in labels):
            return None
    except ValueError:
        pass
    records.sort(key=lambda item: item[0])
    a, b = len(records) * 3 // 5, len(records) * 4 // 5
    if any(records[k - 1][0] == records[k][0] for k in (a, b)):
        return None

    def counts(part):
        first = sum(label == labels[0] for _, label in part)
        return first, len(part) - first

    return counts(records[:a]), counts(records[a:b]), counts(records[b:])


def _matches_prefix(prefix, amounts, source):
    """Check the eight measured amount means and outcome sketch, using f32 tolerance."""
    size = prefix["rows"]
    blocks = prefix["series"]
    target = prefix["nodes"][7]  # node 0 is the dataset, outcome is column 6
    if prefix["ordered"] is not True or len(blocks) != 8 or target[0] != 1:
        return False
    for i, block in enumerate(blocks):
        lo, hi = i * size // 8, (i + 1) * size // 8
        mean = sum(amounts[lo:hi]) / ((hi - lo) * 128)
        if block[3] != 0 or not math.isclose(block[1], mean, abs_tol=1e-7):
            return False
    clear = sum(label == "clear" for _, label in source[:size])
    return math.isclose(target[3], 2 / size, abs_tol=1e-7) and math.isclose(
        target[5], max(clear, size - clear) / size, abs_tol=1e-7
    )


def fixture_support(observations) -> Counts | None:
    """Regenerate only the pinned v1 fixture's ordered source and count its classes.

    The archive stores prefix summaries, not rows. Reproduce the admissible
    binary sources in tools/bbk-trainer/src/dataset_fixture.rs::source_rows at
    672dc55. Match the observed amount series to identify the offset, then
    verify the outcome sketch for all three prefixes. Require an unambiguous
    stream. No receipt, gold decision, case identifier or variant is an input.
    """
    try:
        n = observations[-1]["rows"]
        if type(n) is not int or not 60 <= n <= 84:
            return None
        if [p["rows"] for p in observations] != [n // 3, 2 * n // 3, n]:
            return None
        # The first block falls before the amount step, so its mean fixes
        # the integer offset. Recheck all blocks to reject any inconsistency.
        width = n // 8
        mean = observations[-1]["series"][0][1] * 128
        offset = round(mean - 30 - sum(i % 6 for i in range(width)) / width)
        if not 0 <= offset < 19:
            return None
        amounts = [
            30 + offset + i % 6 + (8 + offset if i >= n // 2 else 0) for i in range(n)
        ]
        matched = None
        for stop in (n, n * 4 // 5):
            source = [
                (i + offset, "late" if i < stop and (i + offset) % 2 else "clear")
                for i in range(n)
            ]
            if all(_matches_prefix(p, amounts, source) for p in observations):
                if matched is not None:
                    return None
                matched = source
        return split_support(matched) if matched is not None else None
    except (KeyError, IndexError, TypeError, ValueError, OverflowError):
        return None
