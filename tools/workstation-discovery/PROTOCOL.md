# Second independent paired stress check

Freeze this design and the generator before scoring either version. The generator is identical to the first stress protocol except for its new seed. The first challenge uncovered interference from unrelated skewed channels and informed the second revision. These fresh draws test whether the changes hold up within the same synthetic families. The instrument was smoke-tested with a dummy function. Separate model development uses the original fixtures. Do not use these scores for parameter tuning.

Run `python -B paired_stress.py --previous OLD --revised NEW --out results` with Python 3.12, NumPy and scikit-learn versions from the project. OLD and NEW each contain a local `explore.py` and the imports that version needs. Use the original PR head f200d932bbd392e3b3d192b991dcbaa8771acfcd and the proposed revision. Use an empty output path. The runner performs no network requests and writes only local results.

## Design

Each arm processes identical tables in a fixed shuffled order. Every table has 600 training and 600 scored rows with eight channels. Each channel has a random positive scale and constant offset. A fixed generator emits independent data and algorithm seeds. Scoring sees only the two numeric matrices and the algorithm seed. Both source directories are loaded in separate Python processes. A SHA-256 digest of the matrix and truth vector must agree for every pair.

- **288 signal tables.** A random Gaussian channel shifts up or down by 2, 3 or 4.5 of its original standard deviations. Each 200-row block contains either 16 randomly scattered shifts or one randomly located 16-row burst. Each of the resulting 12 designs has 12 clean Gaussian tables and 12 tables with three unrelated skewed nuisance channels. Thus every scored table has 48 altered rows and 552 unaltered rows. This checks recurring effects represented in fitting, calibration and scoring. It does not test sudden first-onset changes that appear only after training.
- **720 noise-only tables.** Six balanced families contain 120 independent tables each. Two are symmetric, Gaussian or Student t with four degrees of freedom. Four are skewed, with offset lognormal, gamma, exponential and one-decimal rounded lognormal samples. Each channel can be reflected independently. The lognormal sigma and gamma shape vary by channel. No events are planted.
- **24 ambiguous two-mode tables.** A recurring 4.5-standard-deviation burst is a legitimate secondary operating state. The readings resemble signal tables exactly in distribution. Labels encode the operational distinction that cannot be inferred from those readings alone. Count false alerts separately from the continuous-noise tests.

## Interpretation

All counts use the actual returned flags. Recall and precision are pooled over records in each subgroup. The false-positive rate uses unaltered records as its denominator. Alert tables contain at least one issued flag. Average precision is an unweighted mean over signal tables. For a ranking-only diagnostic, compute the largest recall that could be obtained from each table's scores with at most 0.5% of normal rows incorrectly selected. In these tables that is at most two false alarms. Reject ties that would exceed the limit. This diagnostic uses the answer key after scoring. It is an oracle upper bound for a score threshold and is not the controller’s operating recall.

Report both signal and negative results. Do not pool the ambiguity test with continuous-noise nulls. Subgroups overlap. Timed wall and process CPU intervals cover discovery, including fit and scoring, after one Gaussian warm-up in each process. Exclude data generation, grading, imports and output. One numerical thread is requested. Runtime can vary on a shared host. A single time-ordered pair of benchmark passes is insufficient to rank small latency differences.

## Frozen generator

SHA-256 `d10c3ce452bbbd4ee67eb9bbcdb48c04f9b081e41be567950c48facb2ca6dd49`
