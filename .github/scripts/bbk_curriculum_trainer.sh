#!/usr/bin/env bash
# Share the Classic control executable only within this run's Linux matrix.
set -euo pipefail
[[ "${SOURCE:?}" =~ ^[a-f0-9]{40}$ ]]
[[ "$(git rev-parse HEAD)" == "$SOURCE" ]]
case "${1:?}" in
  stage)
    folder="$RUNNER_TEMP/bbk-curriculum"
    mkdir -p "$folder"
    install -m 600 target/agents/release/bbk-trainer "$folder/bbk-trainer"
    (cd "$folder" && sha256sum bbk-trainer > trainer.sha256)
    ;;
  restore)
    cd "$RUNNER_TEMP/bbk-arms/bbk-mode-classic-control"
    for file in source.txt trainer.sha256 bbk-trainer; do
      [[ -f "$file" && -s "$file" && ! -L "$file" ]] || {
        echo "::error::Missing or invalid Classic control file $file"
        exit 1
      }
    done
    printf '%s\n' "$SOURCE" | cmp - source.txt
    # Compare a fixed filename. Never follow paths supplied by a manifest.
    sha256sum bbk-trainer | cmp - trainer.sha256
    chmod 700 bbk-trainer
    ;;
  *) exit 2 ;;
esac
