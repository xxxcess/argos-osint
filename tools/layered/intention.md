# Why did the leading action change?

Decision replay follows one observation through two scoring passes of the frozen [pilot models](cognition.md). The first pass uses local observations and recurrent memory. The competition view reveals the runner-up of that same pass. The second pass combines a local correction with cross-node messages. The higher legal score wins. Vigil's deferral score includes the calibrated wait threshold.

The native UI embeds six examples. Its restore control substitutes one earlier feature value and displays the two resulting scores. The exporter also records a broader set of reruns for the interactive study. Each rerun fixes the incoming memory, available actions, time and budget. Only the original full action advances the environment.

| Example | First choice | Final choice | Single input restored | Choice after restoration |
| --- | --- | --- | --- | --- |
| V627.12 | Wait | Flag new destinations | Destination novelty | Wait |
| S335.2 | Verify spikes | Check group patterns | Spike rate | Verify spikes |
| V855.11 | Wait | Flag new files | File novelty | Wait |
| S84.2 | Verify missing values | Stop | Missing rate | Verify missing values |
| V886.10 | Flag new destinations | Flag new destinations | Destination novelty | Wait |
| S830.2 | Stop | Stop | Time shift | Verify time shift |

In Vigil session 627, waiting led by 0.271 points on the twelfth window. The alert finished ahead by 0.229. Restoring the previous window's destination novelty score made waiting win by 4.339. Muting outgoing network messages also made waiting win. Individual changes can each reverse a choice. A sensitivity test cannot establish a unique cause or determine whether the alert was correct.

## Scope and controls

Panel 957901 contains 1,024 synthetic sessions per task with fit 31. Each of the six selected examples has the same top two legal choices at both exits and at least a 0.025 point gap at each. We chose four reversals and two retained leads with informative single-feature tests. These are illustrative selections. The table below uses every active decision in the panel, including decisions outside the selection criteria.

| Pilot | Active decisions | Initial and final differ | Suppressing all messages changes final | Suppressing all returns a changed choice to its initial leader |
| --- | ---: | ---: | ---: | ---: |
| Studio | 2,725 | 98 | 283 | 51 |
| Vigil | 18,897 | 131 | 75 | 47 |

Sender tests set a column of the receiving-by-sending adjacency matrix to zero. The remaining weights are unchanged. The local correction remains active even with every edge silenced. Input tests replace either a single scaled coordinate or a pair of Studio features or an entire Vigil channel. Studio uses the initial 22-row estimates in place of 72-row detail. Vigil uses the preceding window. Both passes are recomputed after substitution. A hybrid observation may be atypical. Reruns won by a different third action are excluded from the two-choice display. The browser also omits comparisons with a gap below 0.015.

The routes are fixed visual encodings of candidates. Timing, particle positions and brightness illustrate changes in rank. No live tasks, files, user inputs, policy updates or automated alerts are involved. The native replay remains separate from the live session.

## Reproduce

Run from the repository root using CPU PyTorch and NumPy with the same environment as the paired experiments.

```sh
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1
export PYTHONDONTWRITEBYTECODE=1
python3 tools/layered/intention_tests.py -v
python3 tools/layered/intention.py .agent-scratch/intention
```

The generated decisions.json contains the cards used in the native cloud. The evidence.json file contains the preceding decisions, alternative scores and feature replacements. The audit.json file records weight fingerprints, cutoff and panel counts. The native and research changes are on separate branches. Compare the generated card file byte for byte with apps/fleetworks-desktop/src/cloud/decisions.json in the UI checkout. Refitting reproduced all three files exactly against fingerprint-checked cached weights on the study host.
