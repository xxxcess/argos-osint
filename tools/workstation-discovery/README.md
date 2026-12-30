# Workstation selective discovery experiments

This opt-in Python tool measures three different decisions. Which investigation should Studio suggest? Which fields best answer a weekly comparison question? Which numeric rows deserve scrutiny? Each has its own baseline, budget and answer key.

The tool preserves the primary Studio decision. It never starts a product, changes an installed model, uploads user data or modifies the native cloud. The recommended defaults remain the shipped scorer and the existing shortlist order. The numeric controller is for local exploration.

## Reproduce

Use Python 3.12 in this directory. The first two experiments use the checkout and generated data only. The third reads public CSVs from two local caches. Only pass `--fetch` to download missing public files using curl. The CSV manifests pin URLs, content checks and field roles. No online service is used for inference.

```sh
python3 -m venv .venv
. .venv/bin/activate
python -m pip install -r requirements.txt
export OPENBLAS_NUM_THREADS=1 MKL_NUM_THREADS=1 OMP_NUM_THREADS=1 NUMBA_NUM_THREADS=1
python -m unittest -v test_policy test_scagnostics explore_test test_shortlist
python policy_bench.py --out policy_results
python explore_test.py
python shortlist.py cache/history cache/new --fetch
python -m unittest -v test_shortlist
```

The stored-permutation test requires shortlist outputs. It skips until those files exist. The policy command requires a new output directory. The other two experiments rewrite their generated files under `discovery/` and `shortlist_results/`. Run them on a copy if preserving measurements. Ordinary numeric CSV analysis and the focused tests do not import UMAP or HDBSCAN. The full numeric benchmark exercises both.

## Studio decisions

The baseline is a NumPy replay of [nightly 37a7986](https://github.com/xxxcess/argos-osint/commit/37a7986c5201723a6381448e1f31cdb834a746dc). [studio.py](studio.py) checks the hashes of the two shipped analysis students and the compressed complete and sampled release fixtures. It uses the matching checkout or a local `inputs/` directory containing the same four files. A hash failure requires review before running with a different release. The complete qualification subset is identified by variants present in training and verified against the model's fixture digest. All 16 saved logit probes agreed within 0.000002.

Use the last complete observation and the committed sampled examples. Preserve eligible candidate order, strict thresholds, and first-on-tie behavior. The scenario ID, variant, teacher score and labels are unavailable to the inference function. Model fitting uses the training split only. This measures candidate selection from supplied inputs. It does not exercise native prefilters, overrides, product verification or rendering.

[Controller](policy.py) defaults to the release replay. Every arm returns `primary` and a separate `suggestion`. On complete profiles a guard withholds a proposed link from suggestions when no pair has positive joint recurrence in blocks of 2–24. This is the third pair feature in the native Deep Sets inputs. Only original abstentions can gain a review-only change investigation. Blocked links never become review candidates. Sampled inputs bypass the guard and all secondary models because missing sampled evidence cannot establish absence.

| Complete profiles | Useful | Unsupported | Correct abstentions | Accuracy | Median batch ms |
|---|---:|---:|---:|---:|---:|
| Release | 36 | 24 | 72 | 75.0% | 1.45 |
| Link guard | 36 | 12 | 84 | 83.3% | 1.43 |
| Guard and eligible change | 48 | 12 | 84 | 91.7% | 1.58 |
| Guard and full-feature neighbors | 48 | 12 | 84 | 91.7% | 2.75 |
| Guard and PCA neighbors | 48 | 12 | 84 | 91.7% | 3.12 |
| Guard and selective PCA plus pursuit | 48 | 12 | 84 | 91.7% | 4.31 |
| Same projections on all proposals | 48 | 12 | 84 | 91.7% | 5.33 |

Accuracy credits useful suggestions and correct abstentions. All arms preserve the primary decisions. The table grades what a reviewer would see if the second channel were used. The guard removes 12 unsupported links. Eligibility alone recovers all 12 missed composition shifts. Every eligible change in these training and evaluation fixtures was useful, so the comparison cannot establish discrimination against bad change proposals. All arms still miss 12 cases where the holdout lacks a class. A reliable check requires class support by split. Keep the defaults until a new panel includes hard negatives and independent evidence.

The projected reviewer fits PCA and bounded projection pursuit on training profiles. Each uses up to three dimensions, k-means and an inverse-distance vote over 11 neighbors with 30% smoothed cluster support. Both scores must reach 0.90. This heuristic is uncalibrated. The raw control uses standardized features and local votes alone. Selective review scored 12 of 84 eligible proposals. Scoring every proposal returned the same suggestions. On 480 sampled cases every arm retained 396 useful choices and 84 correct abstentions.

Timings above are medians of 45 warm wall-clock passes per arm on a shared Linux x86-64 host with one numerical thread. Each of seeds 42, 137 and 941 used 15 rotated passes. Setup, parsing and grading are excluded. In `policy_results/`, inspect `scores.csv` by split, `decisions.csv` by case, `timings.csv` for wall and CPU measurements, and `traces.json` for the seed 42 median pass. Category codes 0 through 3 mean correct abstention, useful choice, unsupported choice and missed opportunity. On the original 108 cases every arm was correct. The added 36 were already inspected when designing the guard. These are retrospective measurements and cannot establish native latency or performance on customer datasets.

## Numeric rows

See the [numeric workflow and results](numeric.md) and [scatterplot diagnostics](scagnostics.md). For a new CSV use `python explore.py` with the selected numeric fields. PCA provides the initial overview. Projection pursuit looks for rare contrasts. A quadratic signal can trigger a bounded pair search. A separate calibration split can suppress all flags. Optional UMAP and HDBSCAN supply geometry only.

## Field selection

[shortlist.py](shortlist.py) compares the cached Workstation-Lab weekly field selector with four pursuit rerankers under the [frozen protocol](shortlist_results/protocol.md). This earlier Python selector answers a different question from the Studio model. Each candidate contains a date, a group and a measure. Training used eight [historical sources](real/sources.json), 109 windows and 505 candidate vectors. A 15-neighbor vote with a 25% cluster contribution ranks the existing choices. Cached order remains the default. Every method must return exactly the original members, including empty lists.

| Order | Historical valid first / 240 offers | Fresh valid first / 123 offers | Fresh accuracy / 126 windows | Fresh gains / losses |
|---|---:|---:|---:|---:|
| Cached | 98 | 93 | 76.2% | 0 / 0 |
| Seed 42 | 125 | 69 | 57.1% | 1 / 25 |
| Three-seed average | 113 | 70 | 57.9% | 1 / 24 |
| Unanimous winner | 99 | 91 | 74.6% | 0 / 2 |
| Two votes with 0.10 margin | 102 | 80 | 65.9% | 0 / 13 |

The original 395 lists matched their frozen digest. On seven [new sources](shortlist_results/fresh_sources.json) covering 10,080 records, 110 of the 119 eligible windows had a valid suggestion in the top three. This coverage is identical by construction. The margin rule changed 16 winners. Seven wildlife, five hotel and one flight window lost a valid first answer. In one hotel window it moved special requests ahead of room prices despite the question asking about rates. The other three changes preserved correctness.

The rubric checks alignment to a declared question and available support. These sources were chosen deliberately. Windows from one source are correlated. The new protocol samples by date, while the historical panel used source order. The fresh results argue against activating the reranker. Results include per-source tables, every ordered choice, the paired differences, timing passes and replayable permutations.
