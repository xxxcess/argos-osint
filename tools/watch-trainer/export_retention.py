"""Export only the public chronology observations for native Vigil replay."""

import json
import sys

from challenge import case


def main():
    for index in range(400):
        observations = case("retention_chronology", index)["observations"]
        row = json.dumps(observations, sort_keys=True, separators=(",", ":"))
        sys.stdout.buffer.write(row.encode("utf-8") + b"\n")


if __name__ == "__main__":
    main()
