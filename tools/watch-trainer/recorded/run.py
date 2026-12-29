"""Replay *recorded* streams. No network or monitoring access. Aggregate output only."""
import argparse
import csv
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
WATCH = Path("crates/fleetworks-vigil-runtime/src/watch")
REFERENCE = "6d186385c9c86f5401c9001d78afc8a2d18ce12c"


def compile_arm(dest, deps, reference, base):
    dest.mkdir()
    (dest / "model").mkdir()
    for name in ("evidence.rs", "model.rs", "host_memory.rs", "model/release.rs", "model/release-v2.json",
                 "model/summary.rs"):
        path = WATCH / name
        if reference:
            raw = subprocess.check_output(["git", "show", f"{base}:{path}"], cwd=ROOT)
            # Compile only the reviewed sources from the specified reference.
            (dest / name).write_bytes(raw)
        else:
            shutil.copyfile(ROOT / path, dest / name)
    shutil.copyfile(HERE / "replay.rs", dest / "main.rs")
    cmd = ["rustc", "-O", "--edition=2021", "--cfg", "fleetworks_distilled"]
    if reference:
        cmd.extend(["--cfg", "reference"])
    cmd.extend(["-L", f"dependency={deps['serde'].parent}"])
    for name, path in deps.items():
        cmd.extend(["--extern", f"{name}={path}"])
    subprocess.run([*cmd, "main.rs", "-o", "replay"], cwd=dest, check=True)
    return dest / "replay"


def streams(requests, captures):
    data = {}
    if requests:
        digest = hashlib.sha256(requests.read_bytes()).hexdigest()
        if digest != "57397329e8f749cc8dc5642a0016d8857fc53f898112011388a3951e162f7539":
            raise ValueError("Unexpected browser input")
        with requests.open(newline="") as f:
            for row in csv.DictReader(f):
                stream = data.setdefault(row["stream"], [])
                # A response duration/status is not known at request start.
                stream.append(dict(kind="request", at_ms=int(row["at_ms"]),
                                   host=row["host"], subject=row["subject"]))
    for i, path in enumerate(captures):
        # Never combine owners/sessions, never sort arrivals by a future timestamp.
        with path.open() as f:
            data[f"session-{i}"] = [json.loads(line) for line in f]
    if not data or not all(0 < len(rows) <= 8192 for rows in data.values()):
        raise ValueError("Provide 1 to 8192 arrivals per recorded scope")
    return data


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--requests", type=Path)
    p.add_argument("--capture", type=Path, action="append", default=[])
    p.add_argument("--deps", type=Path, help="Optional existing Rust deps directory")
    p.add_argument("--compare", action="store_true", help="Also compile the fixed #242 reference")
    args = p.parse_args()
    data = streams(args.requests, args.capture)
    payload = "".join(json.dumps(rows) + "\n" for rows in data.values())
    if args.deps:
        deps = {}
        for name in ("serde", "serde_json", "fleetworks_contracts", "sha2"):
            lib, = args.deps.resolve().glob(f"lib{name}-*.rlib")
            deps[name] = lib
    else:
        from importlib.util import module_from_spec, spec_from_file_location
        spec = spec_from_file_location("native_history", HERE.parent / "native-history/run.py")
        setup = module_from_spec(spec)
        spec.loader.exec_module(setup)
        deps = setup.dependencies()
    old = {}
    with tempfile.TemporaryDirectory() as directory:
        for arm in (["reference", "candidate"] if args.compare else ["candidate"]):
            binary = compile_arm(Path(directory) / arm, deps, arm == "reference", REFERENCE)
            response = subprocess.run([binary], input=payload, text=True,
                                      stdout=subprocess.PIPE, check=True)
            for stream, line in zip(data, response.stdout.splitlines(), strict=True):
                report = json.loads(line)
                sequence = report.pop("actions")
                if arm == "reference":
                    old[stream] = sequence
                elif old:
                    report["changed_actions"] = sum(x != y for x, y in zip(
                        sequence, old[stream], strict=True))
                print(json.dumps(dict(source=stream, arm=arm, **report)))


if __name__ == "__main__":
    main()
