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
4. Standardize each candidate by its fitting median and 1.4826 times its median absolute deviation. Use its standard deviation floored at 1e−9 when the robust scale is near zero. Select the side with more observations beyond 3.25 robust units. Require at least five observations and at least 1% but no more than 20% of fitting rows, with at least three times the opposite count. Compare eligible directions by the signed difference in mean tail excess, capped at four units per observation. Select one before examining the calibration split.
5. On the separate calibration rows require the same minimum and maximum support and a one-sided binomial tail probability at most .05 under a symmetric-tail assumption. Guard against continuous skew with a second concentration check using all training rows. A 1.25-unit bin above the cutoff must have at least as many observations as the equally wide band immediately below it and contain at least 35% of the selected tail. If either check fails, abstain. Otherwise flag held-out scores above 3.25. A sign probability under assumed symmetry does not guarantee a 5% false-alarm rate on arbitrary data.
6. Only an explicit neighborhood request runs UMAP and HDBSCAN. This inspection stage cannot alter the scores or flags.

## Synthetic comparison

Run `python -m unittest explore_test -v` for focused tests. Run `python explore_test.py` to regenerate the CSV and JSON evidence in `discovery/`. Use a copy if keeping the recorded run. The benchmark uses one numerical thread per library and a separate warm-up before timing. Wall and process CPU times include fitting, scoring and issuing flags, excluding data generation, grading and files. Elapsed times vary with host load.

Five fresh seeds, 57001–57005, provide 20 paired cases and 80 method runs. Each method sees the same unlabeled first half and is graded on the second half. The [delivery and sensor generators](row_test.py) plant a 45-minute delay and a 4.5 standard deviation shift respectively, each with probability .08. The curve fixture uses 1,200 rows, six unrelated Gaussian fields, a uniform load between −1 and 1 and a response of four times squared load plus Gaussian noise with standard deviation .10. A random 8% in expectation receive an added 1.3. The main null uses eight independent standard-normal fields. The detection rules were developed with earlier synthetic examples. Fresh seeds test repetition within these families.

The raw and exhaustive controls reproduce `row_test.py`, including a forced 10% review budget. Exhaustive timing covers the full earlier call, including its raw control, all four fitted views, clustering and route selection. The raw-gate control uses the new signed score, calibration and abstention with original fields only. The selective path adds PCA, pursuit and conditional relationship analysis. The latter two controls spend part of their training half on calibration. Runtime changes reflect this entire workflow.

| Fixture | Method | Mean AP | Mean recall at 10% | Issued true flags | False flags | Median wall ms |
|---|---|---:|---:|---:|---:|---:|
| Delivery | Raw | .152 | .219 | 200 / 919 | 1,000 | 4.1 |
| | Exhaustive | 1.000 | 1.000 | 919 / 919 | 281 | 2,709.1 |
| | Raw gate | .152 | .217 | 0 / 919 | 0 | 2.9 |
| | Selective | 1.000 | 1.000 | 919 / 919 | 1 | 35.7 |
| Sensor | Raw | .898 | .899 | 198 / 220 | 102 | 2.3 |
| | Exhaustive | .969 | .967 | 213 / 220 | 87 | 607.3 |
| | Raw gate | .996 | .995 | 162 / 220 | 1 | 3.0 |
| | Selective | .996 | .995 | 162 / 220 | 1 | 20.3 |
| Curve | Raw | .114 | .144 | 36 / 253 | 264 | 1.5 |
| | Exhaustive | .181 | .225 | 57 / 253 | 243 | 428.0 |
| | Raw gate | .110 | .133 | 0 / 253 | 0 | 1.9 |
| | Selective | 1.000 | 1.000 | 253 / 253 | 0 | 46.3 |
| Gaussian null | Raw | — | — | — | 300 | 1.6 |
| | Exhaustive | — | — | — | 300 | 442.0 |
| | Raw gate | — | — | — | 0 | 1.7 |
| | Selective | — | — | — | 0 | 12.8 |

AP is average precision. Recall at 10% applies the same hypothetical budget to each ranking, including fallback scores. Issued counts use each method’s actual decision rule and pool all five seeds. The controller found the delay contrast and curved departures in these deliberately favorable scenarios. The single-sensor task exposes the cost of conservative alerting. Although the ranking recovered almost all shifted rows in the top tenth, only 73.6% were flagged at the default threshold. The matched raw gate performed equally well there at lower cost.

An additional 100 independent draws each from Gaussian, Student t with four degrees of freedom and lognormal noise tested abstention. Each draw scored 600 rows. Gaussian and Student noise generated zero flags. One lognormal draw, seed 61228, produced 56 false flags among 600 records. That concentration of errors matters even though the aggregate rate was 56 in 60,000 lognormal rows. Skew, mixtures, dependence, repeated testing, small samples and drift can undermine the gate. Symmetric departures and rare effects below the support floor may be missed.

## Evidence

* `runs.csv` and `summary.csv` contain individual and aggregate measurements. Blank precision and recall denote undefined ratios. Acceptance is blank for fixed-budget methods.
* `traces.json` records all 20 selective runs. `example.json` contains first-seed reports. Each stage records the decision, reason and elapsed milliseconds, including the cost of any probe used to skip a stage.
* `points.json` stores held-out first-seed points by case and method. Each entry contains x, y, z, outcome and source record label. Codes 0, 1, 2 and 3 denote true negative, true positive, false positive and false negative. Raw views display their first three standardized fields. Relationship views display the standardized predictor, response and signed residual. Other projections show their fitted axes. Two-dimensional results use zero depth. Coordinates have five decimal places.
* `null_stress.csv` contains the 300 additional null runs. `neighborhood_request.json` records the explicit UMAP and HDBSCAN check on a separate sensor example. Enabling that inspection preserved the scores and flags exactly.
