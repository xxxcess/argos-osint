"""Matched engine runs for conditional board compute."""
import os
from pathlib import Path
import subprocess
import sys

import board
import board_select
from cognition_board_worker import ARMS

PAIRS = 36
MATCH_SEED = 234679
SEARCH = dict(games=16, budget=64, seed=613753)
WORKER = Path(__file__).with_name('cognition_board_worker.py').resolve()


def run(trainer, source, output):
    seed, search = MATCH_SEED, SEARCH
    board_select.verify(trainer, source)
    for arm in ARMS:
        checkpoint = source / ('moe.pt' if arm == 'moe' else 'layered.pt')
        for task, args in (
            ('matches', ['benchmark-neural', '--pairs', str(PAIRS), '--seed', str(seed),
                         '--mode-suite', 'all']),
            ('search', ['discovery-v2-benchmark', '--games', str(search['games']),
                        '--seed', str(search['seed']), '--budget', str(search['budget'])]),
        ):
            print(arm, task, flush=True)
            path = output / f'{arm}-{task}.json'
            env = dict(os.environ, COG_TRACE=str(path.with_suffix('.trace.json.gz')),
                       COG_ARM=arm, COG_TASK=task, COG_FIT=str(output / 'fit.json'))
            cmd = [str(trainer), *args, '--variant', board.bench.VARIANT, '--python', sys.executable,
                   '--worker', str(WORKER), '--checkpoint', str(checkpoint)]
            with path.open('w') as stream:
                subprocess.run(cmd, stdout=stream, check=True, timeout=600, env=env)


if __name__ == '__main__':
    run(*map(Path, sys.argv[1:]))
