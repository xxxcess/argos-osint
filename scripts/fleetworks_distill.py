"""Regenerate the learned release policies and verify the bytes consumed by Cargo."""
import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
STUDIO = ROOT / "services/api-host/models"
VIGIL = ROOT / "crates/fleetworks-vigil-runtime/src/watch/model"
FIXTURES = ROOT / "tools/dataset-scenarios/release"
CORPUS = {
    "complete": "61d08414373c0055bf1e27992b155efb4231651ab0b7c30be0d0cc2e4d11d1b9",
    "sampled": "aa0a746f6fab25577b877257829531e1e822e29e38249d513bb0ce8b71b3f68c",
}
NAMES = ("analysis-deep-sets.json", "analysis-sampled.json")


def verify(teacher, student, generated):
    source, frozen = teacher.read_bytes(), student.read_bytes()
    if student.is_symlink() or frozen != generated:
        raise ValueError(f"Stale release student {student}. Regenerate and review before shipping.")
    if not 0 < len(frozen) < len(source):
        raise ValueError(f"Expected smaller student for {teacher}")
    return {"teacher_sha256": hashlib.sha256(source).hexdigest(),
            "student_sha256": hashlib.sha256(frozen).hexdigest(),
            "teacher_bytes": len(source), "student_bytes": len(frozen)}


def run(*args):
    subprocess.run([sys.executable, "-B", *args], cwd=ROOT, check=True,
                   env=dict(os.environ, OPENBLAS_NUM_THREADS="1", OMP_NUM_THREADS="1",
                            MKL_NUM_THREADS="1"))


def distill(stage, refresh=False):
    args = []
    for name, expected in CORPUS.items():
        path = stage / f"{name}.jsonl"
        with gzip.open(FIXTURES / (path.name + ".gz")) as src, path.open("wb") as dst:
            shutil.copyfileobj(src, dst)
        if hashlib.sha256(path.read_bytes()).hexdigest() != expected:
            raise ValueError(f"Changed Studio qualification corpus: {name}")
        args.extend([f"--{name}-fixtures", path])
    run("tools/dataset-scenarios/export_studio.py", "--output-dir", stage, *args)
    run("tools/watch-trainer/release_vigil.py", *([] if refresh else ["--check"]))
    report = {}
    for name in NAMES:
        target = STUDIO / "students" / name
        if refresh:
            target.parent.mkdir(exist_ok=True)
            shutil.copyfile(stage / name, target)
        report[name] = verify(STUDIO / name, target, (stage / name).read_bytes())
    # release_vigil --check regenerates the checkpoint and compares every byte.
    vigil = VIGIL / "release-v2.json"
    report["vigil"] = verify(VIGIL / "v1.json", vigil, vigil.read_bytes())
    if json.loads(vigil.read_bytes())["teacher_sha256"] != report["vigil"]["teacher_sha256"]:
        raise ValueError("Unbound Vigil student")
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--refresh", action="store_true", help="update the reviewed release inputs locally")
    parser.add_argument("--report", type=Path)
    options = parser.parse_args()
    with tempfile.TemporaryDirectory() as directory:
        models = distill(Path(directory), options.refresh)
    receipt = json.dumps({"revision": os.getenv("SOURCE_REVISION", os.getenv("GITHUB_SHA")), "models": models, "studio_fixtures": CORPUS},
                         sort_keys=True, indent=2) + "\n"
    print(receipt)
    if options.report:
        options.report.write_text(receipt)
