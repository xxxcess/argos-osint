#!/usr/bin/env bash
# Run from the repository root with CPU torch on PATH.
set -euo pipefail
export MKL_NUM_THREADS=1 OMP_NUM_THREADS=1 PYTHONDONTWRITEBYTECODE=1
SOURCE="$(git rev-parse HEAD)"
git diff --quiet HEAD -- tools/bbk-trainer || { echo 'Commit trainer edits first' >&2; exit 1; }
output="${1:?Pass a new destination directory}"
mkdir "$output"
output="$(cd "$output" && pwd -P)"
python3 scripts/agent_cargo.py build --locked -p bbk-trainer
target/agents/debug/bbk-trainer neural-training --games 96 --seed 42 > "$output/imitation.jsonl"
python3 tools/bbk-trainer/neural/runner.py train --data "$output/imitation.jsonl" \
  --variant cnn-gnn-gru-tcn --checkpoint "$output/imitated.pt" \
  --seed 42 --epochs 8 > "$output/imitation.json"
python3 tools/bbk-trainer/neural/workstation_pack.py \
  --trainer target/agents/debug/bbk-trainer --source "$SOURCE" --output "$output"
(
  cd "$output/workstation-models"
  find models -type f -print0 | sort -z | xargs -0 sha256sum > SHA256SUMS
)
python3 tools/bbk-trainer/neural/two_labs_benchmark.py \
  --checkpoint "$output/workstation-models/models/bbk/fleetworks-moe.pt" \
  --source "$SOURCE" --output "$output"
pack="$output/workstation-models"
checksum_before="$(sha256sum "$pack/SHA256SUMS")"
semantic="$output/two-labs-semantic_trained_moe.pt"
baseline="$output/two-labs-benchmark.json"
inputs_before="$(sha256sum "$semantic" "$baseline")"
(cd "$pack" && sha256sum --check SHA256SUMS)
python3 tools/bbk-trainer/neural/lab_followup.py \
  --checkpoint "$pack/models/bbk/fleetworks-moe.pt" \
  --semantic-checkpoint "$semantic" --baseline-report "$baseline" \
  --source "$SOURCE" --output "$output" \
  | tee "$output/two-lab-followup-receipt.log"
python3 tools/bbk-trainer/neural/lab_followup.py --confirm-stopping \
  --checkpoint "$pack/models/bbk/fleetworks-moe.pt" \
  --semantic-checkpoint "$semantic" --baseline-report "$baseline" \
  --source "$SOURCE" --output "$output" \
  | tee "$output/stopping-confirmation-receipt.log"
test -s "$output/two-lab-followup.json"
test "$(sha256sum "$semantic" "$baseline")" = "$inputs_before"
test "$(sha256sum "$pack/SHA256SUMS")" = "$checksum_before"
(cd "$pack" && sha256sum --check SHA256SUMS)
python3 - "$output" "$SOURCE" <<'PYTHON'
import hashlib
import json
from pathlib import Path
import sys

output, source = Path(sys.argv[1]), sys.argv[2]
def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

seen = set()
for stem in ("two-lab-followup", "stopping-confirmation"):
    report_path = output / f"{stem}.json"
    report = json.loads(report_path.read_text())
    prefix = "BBK_LAB_FOLLOWUP_RECEIPT "
    receipts = [
        json.loads(line[len(prefix):])
        for line in (output / f"{stem}-receipt.log").read_text().splitlines()
        if line.startswith(prefix)
    ]
    assert len(receipts) == 1, "expected one follow-up receipt"
    receipt = receipts[0]
    assert receipt["source_sha"] == report["source_sha"] == source
    assert receipt["report_sha256"] == digest(report_path)
    original = output / "workstation-models/models/bbk/fleetworks-moe.pt"
    semantic = output / "two-labs-semantic_trained_moe.pt"
    baseline_path = output / "two-labs-benchmark.json"
    baseline = json.loads(baseline_path.read_text())
    assert baseline["source_sha"] == source
    assert report["initial_checkpoint_sha256"] == baseline["initial_checkpoint_sha256"] == digest(original)
    assert report["semantic_checkpoint_sha256"] == baseline["training"]["semantic_trained_moe"]["checkpoint_sha256"] == digest(semantic)
    assert report["baseline_report_sha256"] == digest(baseline_path)
    assert report["heldout_cases"] == 576
    assert not seen.intersection(report["heldout_seeds"])
    seen.update(report["heldout_seeds"])
print("Verified follow-up receipt, source and all input hashes")
PYTHON
