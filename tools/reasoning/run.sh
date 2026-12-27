#!/usr/bin/env bash
# Run from the repository root. Keep generated fixtures and checkpoints private.
set -euo pipefail
export OMP_NUM_THREADS=1 MKL_NUM_THREADS=1 OPENBLAS_NUM_THREADS=1 PYTHONDONTWRITEBYTECODE=1
d=${1:-.agent-scratch/reasoning-run}
lab=tools/reasoning
mkdir -p "$(dirname "$d")" target/agents
mkdir "$d"
git rev-parse HEAD > "$d/revision"
python3 scripts/agent_cargo.py build --locked --release -p bbk-trainer
rustc --edition 2024 -O "$lab/native.rs" -o target/agents/reasoning-max
python3 -m unittest discover -s "$lab"
python3 "$lab/fit_bbk.py" "$d" > "$d/fit.json"
model="$d/fleetworks-moe.pt"
python3 "$lab/bbk.py" "$model" "$d/bbk" --jobs 4
python3 "$lab/bbk.py" "$model" "$d/confirm" --confirm --seed 2938571 --pairs 108 --games 128
python3 "$lab/labs.py" --checkpoint "$model" --output "$d/labs.json"
python3 "$lab/equal_work.py" "$d/labs.semantic.pt" > "$d/equal-work.json"
python3 "$lab/reforward.py" labs "$d" > "$d/reforward-labs.json"
for run in studio studio-second studio-third; do
    python3 "$lab/studio.py" --output "$d/$run.json"
done
python3 "$lab/vigil.py" > "$d/vigil.json"
python3 "$lab/reforward.py" vigil "$d" > "$d/reforward-vigil.json"
python3 tools/watch-trainer/train.py --native-replay "$d/vigil-native-v1.jsonl"
FLEETWORKS_VIGIL_REPLAY="$(realpath "$d/vigil-native-v1.jsonl")" \
    python3 scripts/agent_cargo.py test --locked --release -p fleetworks-vigil-runtime \
    --features embedded watch::model::tests::native_replay_parity -- --ignored --exact --nocapture
python3 "$lab/audit.py" "$d" > "$d/audit.json"
