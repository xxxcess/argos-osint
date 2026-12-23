import csv
import hashlib
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from fleetworks_csv_oracle import HEADER, ROW_SIZES, csv_bytes, inspect_fixture, make_record, write_fixture


class CsvOracleTests(unittest.TestCase):
    def setUp(self):
        temporary = TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)

    def test_exact_size_mixed_fixture(self):
        size = 65_537
        path = self.root / "mixed.csv"
        write_fixture(path, size)

        payload = path.read_bytes()
        self.assertEqual(len(payload), size)
        self.assertEqual(payload[8191:8194], "界".encode())
        with path.open(encoding="utf-8", newline="") as fixture:
            header, *rows = csv.reader(fixture, strict=True)
        self.assertTrue(all(len(row) == len(header) for row in rows))
        self.assertIn('São Paulo, "East"\nsecond line', [row[1] for row in rows])
        self.assertIn("東京\r\nthird line", [row[1] for row in rows])
        self.assertEqual(max(len(cell.encode()) for row in rows for cell in row), 4096)
        self.assertLess(min(sum(len(cell.encode()) for cell in row) for row in rows), 192)
        self.assertGreater(max(sum(len(cell.encode()) for cell in row) for row in rows), 16_000)

        report = inspect_fixture(path)
        self.assertEqual(report["sha256"], hashlib.sha256(payload).hexdigest())
        self.assertEqual(report["size_bytes"], size)
        self.assertEqual(report["accepted_rows"], len(rows))
        self.assertEqual(report["rejected_rows"], 0)
        self.assertEqual(report["rejected_lines"], [])

    def test_repeated_rows_match_individually_encoded_records(self):
        header = csv_bytes(HEADER)
        expected = header + b"".join(
            make_record(i + 1, size, len(header))
            for i, size in enumerate(ROW_SIZES * 12)
        )
        path = self.root / "repeated.csv"
        write_fixture(path, len(expected))
        self.assertEqual(path.read_bytes(), expected)

    def test_wrong_width_final_record_rejects_all_rows(self):
        valid_path = self.root / "valid.csv"
        malformed_path = self.root / "malformed.csv"
        size = 65_539
        write_fixture(valid_path, size)
        write_fixture(malformed_path, size, malformed=True)

        valid = valid_path.read_bytes()
        malformed = malformed_path.read_bytes()
        self.assertEqual(len(malformed), size)
        self.assertEqual(malformed[:-2], valid[:-2])
        self.assertEqual(malformed[-2:], b"x\n")
        result = inspect_fixture(malformed_path)
        self.assertEqual(result["sha256"], hashlib.sha256(malformed).hexdigest())
        self.assertEqual(result["valid_rows"], inspect_fixture(valid_path)["valid_rows"] - 1)
        self.assertEqual(result["accepted_rows"], 0)
        self.assertEqual(result["rejected_rows"], 1)
        self.assertEqual(len(result["rejected_lines"]), 1)
        self.assertIsNone(result["rows_sha256"])

    def test_rejected_lines_are_physical_record_starts(self):
        path = self.root / "ragged.csv"
        path.write_bytes(b'left,right\n"prior\r\nvalid",1\n"short\nrecord"\nwide,row,here\nok,2\n')
        report = inspect_fixture(path)
        self.assertEqual(report["valid_rows"], 2)
        self.assertEqual(report["accepted_rows"], 0)
        self.assertEqual(report["rejected_rows"], 2)
        self.assertEqual(report["rejected_lines"], [4, 6])

    def test_digest_uses_public_row_ids_and_exact_decoded_cells(self):
        path = self.root / "known.csv"
        path.write_bytes('left,right\n"café\r\nmetro","""quote"""\n,\n'.encode())
        expected = hashlib.sha256('1:café\r\nmetro\x1f"quote"\x1f\n2:\x1f\x1f\n'.encode())
        report = inspect_fixture(path)
        self.assertEqual(report["accepted_rows"], 2)
        self.assertEqual(report["rows_sha256"], expected.hexdigest())

    def test_generator_preserves_existing_file(self):
        path = self.root / "existing.csv"
        path.write_bytes(b"existing")
        with self.assertRaises(FileExistsError):
            write_fixture(path, 65_536)
        self.assertEqual(path.read_bytes(), b"existing")


if __name__ == "__main__":
    unittest.main()
