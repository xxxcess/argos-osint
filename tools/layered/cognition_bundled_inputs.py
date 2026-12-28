"""Collect a fresh paired Studio cohort using the audited v1 replay."""
import argparse
import json
from pathlib import Path

import reorg_bundled_inputs as replay

TRAIN, TEST, N = 91000, 94000, 1600


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trainer", type=Path)
    replay.TRAIN, replay.TEST, replay.N = TRAIN, TEST, N
    print(json.dumps(replay.collect(parser.parse_args().trainer), allow_nan=False))
