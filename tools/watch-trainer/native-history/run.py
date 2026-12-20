"""Run a single-threaded retained-memory comparison against this checkout's Vigil."""
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
WATCH = ROOT / "crates/fleetworks-vigil-runtime/src/watch"


def dependencies():
    # Cargo resolves the contract crate's own dependencies from the workspace
    # lock. Avoid linking unrelated or stale rlibs from the shared target.
    result = subprocess.run(
        ["cargo", "build", "--locked", "-p", "fleetworks-contracts", "--message-format=json"],
        cwd=ROOT, text=True, stdout=subprocess.PIPE, check=True,
    )
    names = {"fleetworks_contracts", "serde", "serde_json", "sha2"}
    libs = {}
    for line in result.stdout.splitlines():
        item = json.loads(line)
        if item["reason"] != "compiler-artifact":
            continue
        name = item["target"]["name"]
        if name not in names or (name == "serde" and "derive" not in item["features"]):
            continue
        for filename in item["filenames"]:
            path = Path(filename)
            if path.suffix == ".rlib" and (name == "fleetworks_contracts" or path.parent.name == "deps"):
                if libs.setdefault(name, path) != path:
                    raise ValueError(f"ambiguous dependency {name}")
    if names != libs.keys():
        raise ValueError(f"missing dependencies {names - libs.keys()}")
    return libs


def main():
    libs = dependencies()
    with tempfile.TemporaryDirectory() as directory:
        tmp = Path(directory)
        # Keep the private history functions and counting allocator out of
        # shipped interfaces. Compile the unchanged module plus a local probe.
        shutil.copyfile(HERE / "main.rs", tmp / "main.rs")
        shutil.copytree(WATCH / "model", tmp / "model")
        (tmp / "model.rs").write_bytes(
            (WATCH / "model.rs").read_bytes() + b"\n" + (HERE / "probe.rs").read_bytes()
        )
        args = ["rustc", "--edition=2021", "-A", "dead_code", "-L",
                f"dependency={libs['serde'].parent}"]
        for name, path in libs.items():
            args.extend(["--extern", f"{name}={path}"])
        subprocess.run([*args, "main.rs", "-o", "measure"], cwd=tmp, check=True)
        subprocess.run([tmp / "measure"], cwd=tmp, check=True)


if __name__ == "__main__":
    main()
