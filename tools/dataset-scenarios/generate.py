"""Generate isolated CSVs or a reproducible partitioned Fleetworks corpus."""
import argparse
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from contextlib import ExitStack
import csv
import hashlib
import json
from pathlib import Path
import tempfile

from scenarios import COUNT, MAX_STUDIO_FIELDS, VERSION, scenario
from truth import answer


class Sink:
    def __init__(self, file):
        self.file = file
        self.digest = hashlib.sha256()

    def write(self, line):
        raw = line.encode("utf-8")
        self.digest.update(raw)
        if self.file is not None:
            self.file.write(raw)


def emit(s, file=None):
    """Hash the exact CSV bytes while checking facts from that same row stream."""
    sink = Sink(file)
    writer = csv.writer(sink, lineterminator="\n")
    writer.writerow(s.columns)

    def observed():
        for row in s.rows():
            writer.writerow(row)
            yield row

    facts = answer(s, observed())
    return dict(version=VERSION, id=s.index, split=s.split, domain=s.domain,
                rows=s.size, width=len(s.fields), studio_width=len(s.fields) <= MAX_STUDIO_FIELDS,
                order=s.order, family=s.family, question=s.question, fields=s.fields,
                shape=s.shape, sha256=sink.digest.hexdigest(), expected=facts)


def run_case(args):
    index, folder = args
    s = scenario(index)
    if folder is None:
        return emit(s)
    # File names must not reveal the family (index modulo task count).
    token = hashlib.sha256(f"{VERSION}:{index}".encode()).hexdigest()[:24]
    target = folder / s.split / token[:2] / f"{token}.csv"
    target.parent.mkdir(parents=True, exist_ok=True)
    with target.open("xb") as stream:
        return dict(emit(s, stream), file=target.relative_to(folder).as_posix())


def records(start, stop, folder, workers, split):
    # Bound pending tasks on Python versions where map submits eagerly.
    with ProcessPoolExecutor(max_workers=workers) as pool:
        for first in range(start, stop, 2048):
            cases = ((idx, folder) for idx in range(first, min(stop, first + 2048))
                     if split == "all" or scenario(idx).split == split)
            yield from pool.map(run_case, cases, chunksize=8)


def catalog(out, start, stop, workers, keep_csv, split):
    if not (0 <= start < stop <= COUNT and 1 <= workers <= 32):
        raise ValueError("invalid range or worker count")
    splits = Counter()
    domains = Counter()
    families = Counter()
    sizes = Counter()
    widths = Counter()
    types = set()
    shapes = set()
    role_shapes = set()
    hashes = set()
    total = 0
    with ExitStack() as stack:
        keys = {}
        for rec in records(start, stop, out / "inputs" if keep_csv else None, workers, split):
            part = rec["split"]
            if part not in keys:
                keys[part] = stack.enter_context((out / f"{part}.jsonl").open("x", encoding="utf8"))
            splits[part] += 1
            domains[rec["domain"]] += 1
            families[rec["family"]] += 1
            sizes[rec["rows"]] += 1
            widths[rec["width"]] += 1
            total += rec["rows"]
            shapes.add(rec["shape"])
            types.update(t for _, t, _ in rec["fields"])
            role_shapes.add(hashlib.sha256(json.dumps(sorted(
                (role, kind) for role, kind, _ in rec["fields"])).encode()).digest())
            if rec["sha256"] in hashes or not rec["studio_width"]:
                raise ValueError(f"duplicate CSV or unsupported width at {rec['id']}")
            hashes.add(rec["sha256"])
            keys[part].write(json.dumps(rec, ensure_ascii=False, separators=(",", ":")) + "\n")
    if not hashes:
        raise ValueError("no scenarios in selected split and range")
    if len(role_shapes) != len(hashes) or len(shapes) != len(hashes):
        raise ValueError("reused role and type structure")
    return dict(version=VERSION, start=start, stop=stop, scenarios=len(hashes), total_rows=total,
                unique_type_multisets=len(shapes), unique_role_shapes=len(role_shapes),
                splits=splits, domains=domains, families=families, sizes=sizes, widths=widths,
                types=sorted(types), saved_csv=keep_csv)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    cmds = parser.add_subparsers(dest="command", required=True)
    one = cmds.add_parser("one", help="write one dataset and a separate answer key")
    one.add_argument("id", type=int)
    one.add_argument("--rows", type=int)
    one.add_argument("--width", type=int)
    batch = cmds.add_parser("corpus", help="generate, hash and check every selected table")
    batch.add_argument("--start", type=int, default=0)
    batch.add_argument("--stop", type=int, default=COUNT, help="exclusive")
    batch.add_argument("--workers", type=int, default=2)
    batch.add_argument("--keep-csv", action="store_true", help="retain CSVs as well as keys")
    batch.add_argument("--split", choices=("train", "calibration", "test", "all"), default="all")
    for cmd in [one, batch]:
        cmd.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    out = args.out.resolve()
    if out.exists():
        parser.error("choose a new output directory")
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out.parent) as scratch:
        staging = Path(scratch) / "results"
        staging.mkdir()
        if args.command == "one":
            s = scenario(args.id, rows=args.rows, width=args.width)
            with (staging / "data.csv").open("xb") as f:
                report = emit(s, f)
            name = "answer.json"
        else:
            report = catalog(staging, args.start, args.stop, args.workers, args.keep_csv, args.split)
            name = "summary.json"
        (staging / name).write_text(json.dumps(report, indent=2, sort_keys=True) + "\n", encoding="utf8")
        staging.rename(out)
    print(json.dumps(report, sort_keys=True))


if __name__ == "__main__":
    main()
