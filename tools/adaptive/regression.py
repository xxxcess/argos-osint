"""Run only after fitting. No evaluation rows or answers enter training."""
import csv
import hashlib
import io
import json

from panels import Panel, TOOLS, table_checks

# Public schema mapping. Ignore text, derived labels and unsupported units.
SCHEMAS = {
    "penguins": "ccnnnnc-",
    "weather": "tnnnn",
    "airports": "c-ncc---",
    "carbon": "t-nnnn",
    "wti": "tn",
    "population": "-ctn",
    "gdp": "-ctn",
    "events": "-tnnnnc-ccnn",
}
TYPES = {"c": "category", "t": "date", "n": "decimal", "-": "ignored"}


def snapshots():
    root = TOOLS / "dataset-evaluation"
    manifest = json.loads((root / "manifest.json").read_bytes())
    if manifest["usage"] != "evaluation_only" or manifest["version"] != 1:
        raise ValueError("expected frozen evaluation-only snapshots")
    for name, schema in SCHEMAS.items():
        metadata = manifest["datasets"][name]
        raw = (root / "snapshots" / f"{name}.csv").read_bytes()
        if hashlib.sha256(raw).hexdigest() != metadata["sha256"]:
            raise ValueError(f"snapshot digest mismatch for {name}")
        records = csv.reader(io.StringIO(raw.decode("utf-8"), newline=""), strict=True)
        if next(records) != metadata["columns"] or len(schema) != len(metadata["columns"]):
            raise ValueError(f"schema drift for {name}")
        rows = [["" if name == "penguins" and v == "NA" else v for v in r] for r in records]
        if len(rows) != metadata["rows"] or any(len(r) != len(schema) for r in rows):
            raise ValueError(f"row drift for {name}")
        checks = tuple(table_checks([TYPES[k] for k in schema], rows))
        yield Panel(name, name, checks), metadata
