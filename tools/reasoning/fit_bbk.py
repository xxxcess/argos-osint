"""Regenerate only the primary MoE using the workstation pack recipe."""

import argparse
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools/bbk-trainer/neural"))
import workstation_pack as pack


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    trainer = ROOT / "target/agents/release/bbk-trainer"
    encoder = args.output / "encoder.pt"
    moe = args.output / pack.CHECKPOINT_NAME
    _, first = pack.fit(trainer, encoder, pack.FIT_SEED)
    _, second = pack.fit(trainer, moe, pack.TRAINING_SEED, encoder=encoder)
    pack.verify_encoder(encoder, moe)
    print(json.dumps({"encoder": first, "head": second, "sha256": pack.sha256(moe)}))


if __name__ == "__main__":
    main()
