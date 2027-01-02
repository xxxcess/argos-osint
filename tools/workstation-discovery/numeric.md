# Selective discovery in a local numeric CSV

The controller looks for an unusually concentrated tail of observations on a single field, a sparse contrast or a curved relationship. It can return no flags. Scores are review priorities. Check the named fields in the source records before interpreting an alert. This offline experiment does not measure the native Workstation recommendation policy.

## Use

From the study directory with the pinned dependencies installed, select finite numeric fields. Omit identifiers, outcome labels and answer columns. The command reads a UTF-8 CSV with a header in file order and writes a fresh output directory.

```sh
python explore.py trips.csv --fields planned actual distance packages weight volume --seed 42 --out review
```

* Use 80–8,192 rows and 2–64 distinct selected fields. The first half supplies training and calibration, and the second half is scored. The record numbers count data rows from one and exclude the header. Sorted or drifting samples can change the findings. With fewer than 150 rows, the default split lacks the minimum calibration support to flag a tail. Rankings remain available.
* `--relationships auto` is the default. Use `on` for explicit pair diagnostics or `off` to bypass them. Add `--neighborhoods` to fit UMAP and HDBSCAN for separate exploration. The additional coordinates and assigned group IDs appear in `neighborhoods.csv`, with −1 for noise.
* `ranked.csv` includes review flags, selected scores, maximum absolute raw-field deviations, display coordinates and principal components. An abstention retains the raw ranking with all flags cleared. The scoring threshold applies only to an accepted direction.
* `fit.json` records the route, counts, decisions, elapsed times and fitted parameters. Look under the calibration stage for the winning field, weights or relationship. Standardize each varying field using the saved training mean and scale. For a quadratic relationship the three coefficients are the intercept, linear and squared terms in standardized units. Subtract the modeled response from the observed response to obtain a residual. For a pursuit axis use the weighted sum of standardized fields. Center, scale and multiply by the selected sign to reproduce its review score.

The Python API accepts independent arrays of 40–4,096 training rows and 1–4,096 held-out rows. The same fields must appear in the same order. This example runs directly with a synthetic fixture.

```python
from explore import discover
from explore_test import CASES, fixture

x, _ = fixture("curve", 57001)
result = discover(x[:600], x[600:], CASES["curve"], seed=57001)
print(result["report"]["route"], result["report"]["flagged"])
print(result["report"]["stages"][4])
```

## How the controller decides

1. Reserve the last third of the training rows for calibration. Fit scaling on the remainder and omit constant columns. Retain a raw ranking and profile up to three principal components. PCA gives the overview and does not decide which records to flag.
2. Search the fitting rows using the bounded directions in `projection.pursue`. Score individual fields and up to three contrasts. This branch avoids fitting a clusterer when scoring tails.
3. Under automatic routing, check whether the absolute correlation of one squared standardized feature with another feature exceeds .55 and beats their absolute linear correlation by more than .20. When triggered, run [six scatterplot diagnostics](scagnostics.md) on at most 24 pairs. Consider the four highest ranked pairs in both directions. Six iterations of robust weighted least squares estimate quadratic responses. Retain nondegenerate residuals whose median absolute error is less than 60% of the error from a constant median. The fit is for exploratory ranking and cannot establish a cause.
4. Standardize each candidate by its fitting median and 1.4826 times its median absolute deviation. Use its standard deviation floored at 1e−9 when the robust scale is near zero. Select the side with more observations beyond 3.25 robust units. Require at least five observations and at least 1% but no more than 20% of fitting rows, with at least three times the opposite count.
5. The [shift detector](shift.py) fits two normal populations with a common variance in each eligible direction. Up to 32 expectation-maximization iterations estimate their centers, variance and minority weight. Require a 1–20% minority and three standard deviations between centers. Compare the fitted log likelihood to the stronger of two single-population backgrounds. One is Gaussian after a Yeo–Johnson transform with power chosen from 0, .25, .5, .75 and 1, including the Jacobian. The other is a symmetric Student t with four degrees of freedom and a robust scale. Nominate one direction by the largest fitting improvement. This avoids an unrelated skewed column dominating by tail size alone.
6. Require a fitting gain of at least log(n) for n fitting rows. The decision boundary is the larger of the two-population posterior crossover and three within-group standard deviations above the background mean in the signed direction. On independent calibration rows require 1–20% above that cutoff, at least five readings, a one-sided binomial sign probability at most .05 and a summed log likelihood improvement of at least log(10) over both backgrounds. No second try is allowed. These heuristics do not guarantee a particular error rate. A failed check retains the raw ranking with no alerts.
7. Read the actual cutoff from the calibration stage's `threshold` when accepted. The initial 3.25 cutoff screens directions. The new cutoff decides which scored rows to flag. Only an explicit neighborhood request runs UMAP and HDBSCAN. This inspection stage cannot alter the scores or flags.

## Paired replay

Run `python -m unittest explore_test -v` for focused tests. Run `python explore_test.py` to regenerate the CSV and JSON evidence in `discovery/`. Use a copy to preserve measurements. The benchmark uses a separate warm-up before timing. Wall and process CPU times include fitting, scoring and issuing flags, excluding data generation, grading and files. Use the single-thread settings from the [experiment guide](README.md).

Five previously studied seeds, 57001–57005, provide 20 cases and 100 method runs. Each method sees the unlabeled first half and is graded on the second half. [Delivery and sensor](row_test.py) plant a 45-minute delay and a 4.5 standard deviation shift respectively, each with probability .08. The [curve fixture](explore_test.py) uses a quadratic response to load with a shift of 1.3 on about 8% of the rows. The main null has independent standard-normal fields.

The raw and exhaustive controls always select 10% of the rows. Exhaustive includes all four views, clustering and route selection. The raw gate uses the old sign and tail-concentration checks on original fields alone. Previous reproduces f200d93 with `discover(..., legacy=True)`, including a fixed 3.25 robust-unit alert cutoff. Selective is the revised default. The three gates reserve one third of training for calibration. Timings vary with shared-host load.

| Fixture | Method | Mean AP | Mean recall at 10% | Issued true flags | False flags | Median wall ms |
|---|---|---:|---:|---:|---:|---:|
| Delivery | Raw | 0.152 | 0.219 | 200 / 919 | 1000 | 2.7 |
|  | Exhaustive | 1.000 | 1.000 | 919 / 919 | 281 | 2,170.0 |
|  | Raw Gate | 0.152 | 0.217 | 0 / 919 | 0 | 2.0 |
|  | Previous | 1.000 | 1.000 | 919 / 919 | 1 | 30.4 |
|  | Selective | 1.000 | 1.000 | 919 / 919 | 0 | 30.4 |
| Sensor | Raw | 0.898 | 0.899 | 198 / 220 | 102 | 1.3 |
|  | Exhaustive | 0.969 | 0.967 | 213 / 220 | 87 | 374.3 |
|  | Raw Gate | 0.996 | 0.995 | 162 / 220 | 1 | 1.4 |
|  | Previous | 0.996 | 0.995 | 162 / 220 | 1 | 11.7 |
|  | Selective | 0.996 | 0.995 | 211 / 220 | 3 | 15.4 |
| Curve | Raw | 0.114 | 0.144 | 36 / 253 | 264 | 1.6 |
|  | Exhaustive | 0.181 | 0.225 | 57 / 253 | 243 | 392.4 |
|  | Raw Gate | 0.110 | 0.133 | 0 / 253 | 0 | 1.6 |
|  | Previous | 1.000 | 1.000 | 253 / 253 | 0 | 43.0 |
|  | Selective | 1.000 | 1.000 | 253 / 253 | 0 | 43.3 |
| Null | Raw | — | — | — | 300 | 1.4 |
|  | Exhaustive | — | — | — | 300 | 411.1 |
|  | Raw Gate | — | — | — | 0 | 1.5 |
|  | Previous | — | — | — | 0 | 11.2 |
|  | Selective | — | — | — | 0 | 10.3 |

Average precision (AP) and recall at 10% measure ranking. The sensor ranking was already strong. The main improvement here comes from flagging 211 of 220 planted events instead of 162. False positives increased from one to three. All 919 delays and 253 curved departures were found with no false positives. On 100 draws each of Gaussian, Student t and lognormal noise the original rule made 56 false alerts in one lognormal draw, seed 61228. The new rule made none.

## Independent stress test

The [confirmation protocol](PROTOCOL.md) fixes the generator and score definitions. Run [paired_stress.py](paired_stress.py) with the prior tool directory at f200d93 and this directory as the revised implementation. The runner imports Python from both locations, so supply trusted local checkouts. Only the first challenge informed selection changes. A second set of 1,032 tables used different seeds after the detector was frozen.

| Confirmation panel | Previous | Revised |
|---|---:|---:|
| Recovered at 2 standard deviations | 7 / 4,608 | 0 / 4,608 |
| Recovered at 3 standard deviations | 5 / 4,608 | 543 / 4,608 |
| Recovered at 4.5 standard deviations | 1,616 / 4,608 | 4,265 / 4,608 |
| Precision across all 288 signal tables | 92.6% | 98.0% |
| Recall across all signal tables | 11.8% | 34.8% |
| False flags on signal tables | 130 | 98 |
| False flags on 480 continuous or rounded skewed noise tables | 248 | 0 |
| False flags on 240 symmetric noise tables | 0 | 0 |
| False flags on 24 legitimate two-mode tables | 912 | 1,100 |
| Median fit and score per signal table | 11.15 ms | 20.00 ms |

The detector identified strong shifts even when three unrelated channels were skewed. It missed the two-standard-deviation effects and most moderate shifts. An unusual second operating mode can be entirely legitimate. The ambiguity control deliberately gives a recurring shift that meaning, which these values alone cannot reveal. Treat flags as requests to inspect context. The data must represent recurring conditions in both fitting and calibration. A new regime that first appears after calibration may go undetected.

## Evidence

* `runs.csv` and `summary.csv` contain individual and aggregate measurements. Blank precision and recall denote undefined ratios. Acceptance is blank for fixed-budget methods.
* `traces.json` records all 20 selective runs. `example.json` contains first-seed reports. Each stage records the decision, reason and elapsed milliseconds, including the cost of any probe used to skip a stage.
* `points.json` stores held-out first-seed points by case and method. Each entry contains x, y, z, outcome and source record label. Codes 0, 1, 2 and 3 denote true negative, true positive, false positive and false negative. Raw views display their first three standardized fields. Relationship views display the standardized predictor, response and signed residual. Other projections show their fitted axes. Two-dimensional results use zero depth. Coordinates have five decimal places.
* `null_stress.csv` contains the 300 additional null runs. `neighborhood_request.json` records the explicit UMAP and HDBSCAN check on a separate sensor example. Enabling that inspection preserved the scores and flags exactly.
