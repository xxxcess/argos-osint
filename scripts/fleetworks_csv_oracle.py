#!/usr/bin/env python3
"""Generate and independently parse an exact-size synthetic CSV for ING-2."""

import argparse
import csv
import hashlib
import io
import json
from pathlib import Path


CELL_BYTES = 4096
MAX_FIXTURE_BYTES = 1024**3
ROW_SIZES = (16 * 1024, 192, 4096, 8192)
UTF8_SPLIT = 8191
HEADER = ["item", "note", *(f"padding_{n}" for n in range(1, 9))]
NOTES = ['São Paulo, "East"\nsecond line', "東京\r\nthird line", "München 💡", ""]


def csv_bytes(cells: list[str]) -> bytes:
    buffer = io.StringIO(newline="")
    csv.writer(buffer, lineterminator="\n").writerow(cells)
    return buffer.getvalue().encode("utf-8")


def make_record(number: int, size: int, header_size: int) -> bytes:
    cells = [f"item-{number:07d}", NOTES[(number - 1) % len(NOTES)]]
    if number == 1:
        cells.append("a" * CELL_BYTES)
        # The separator before the next cell replaces the encoded terminator.
        prefix_size = header_size + len(csv_bytes(cells))
        cells.append("b" * (UTF8_SPLIT - prefix_size) + "界")

    unfilled = len(HEADER) - len(cells)
    padding = size - len(csv_bytes(cells + [""] * unfilled))
    if not 0 <= padding <= unfilled * CELL_BYTES:
        raise ValueError(f"cannot fit record {number} in {size} bytes")
    for _ in range(unfilled):
        count = min(padding, CELL_BYTES)
        cells.append("c" * count)
        padding -= count
    return csv_bytes(cells)


def write_fixture(path: Path, size: int, *, malformed: bool = False) -> None:
    header = csv_bytes(HEADER)
    minimum = len(header) + ROW_SIZES[0]
    if not minimum <= size <= MAX_FIXTURE_BYTES:
        raise ValueError(f"fixture size must be between {minimum} and {MAX_FIXTURE_BYTES} bytes")

    # Interior rows repeat the same quoted note and padding. Keep the UTF-8
    # boundary row and variable-length tail on the full writer path.
    suffixes = {}
    with path.open("xb") as fixture:
        fixture.write(header)
        remaining = size - len(header)
        number = 1
        while remaining:
            target = ROW_SIZES[(number - 1) % len(ROW_SIZES)]
            # Use the tail as padding instead of creating an undersized record.
            record_size = remaining if remaining <= target + ROW_SIZES[1] else target
            if number == 1 or record_size == remaining:
                record = make_record(number, record_size, len(header))
            else:
                identifier = f"item-{number:07d}".encode("ascii")
                key = ((number - 1) % len(NOTES), record_size, len(identifier))
                if key not in suffixes:
                    template = make_record(number, record_size, len(header))
                    suffixes[key] = template[len(identifier):]
                record = identifier + suffixes[key]
            if malformed and record_size == remaining:
                # The final field is empty. Remove its separator without
                # changing the file length or introducing a quoting error.
                if not record.endswith(b",\n"):
                    raise ValueError("the malformed record requires an empty last field")
                record = record[:-2] + b"x\n"
            fixture.write(record)
            remaining -= len(record)
            number += 1


def inspect_fixture(path: Path) -> dict:
    """Read the original bytes and parse records with Python's CSV reader."""
    raw_digest = hashlib.sha256()
    size = 0
    with path.open("rb") as fixture:
        while chunk := fixture.read(1024 * 1024):
            raw_digest.update(chunk)
            size += len(chunk)

    rows_digest = hashlib.sha256()
    valid_rows = 0
    rejected_lines = []
    with path.open(encoding="utf-8", newline="") as fixture:
        reader = csv.reader(fixture, strict=True)
        header = next(reader, None)
        if not header:
            raise ValueError("expected a CSV header")
        previous_line = reader.line_num
        for number, row in enumerate(reader, 1):
            # A quoted record may span physical lines. Record where it began.
            record_line = previous_line + 1
            previous_line = reader.line_num
            if len(row) != len(header):
                rejected_lines.append(record_line)
                continue
            valid_rows += 1
            # Match digest_all_rows using the unpadded public row ID.
            values = "\x1f".join(row)
            rows_digest.update(f"{number}:{values}\x1f\n".encode("utf-8"))

    return {
        "size_bytes": size,
        "sha256": raw_digest.hexdigest(),
        "valid_rows": valid_rows,
        "accepted_rows": valid_rows if not rejected_lines else 0,
        "rejected_rows": len(rejected_lines),
        "rejected_lines": rejected_lines,
        "rows_sha256": rows_digest.hexdigest() if not rejected_lines else None,
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path, help="Path to a new CSV file")
    parser.add_argument("--bytes", required=True, type=int, help="Exact fixture length in bytes")
    parser.add_argument("--malformed", action="store_true", help="Give the final record the wrong width")
    args = parser.parse_args()
    try:
        write_fixture(args.output, args.bytes, malformed=args.malformed)
        report = inspect_fixture(args.output)
    except (OSError, ValueError, csv.Error) as error:
        parser.error(str(error))
    print(json.dumps(report))


if __name__ == "__main__":
    main()
