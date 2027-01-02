# Workstation recognition study

This optional, offline experiment separates evidence that a table supports an operation from evidence that the result will be useful. The app does not load the fitted heads. It uses the existing student, checks recent weeks during candidate selection, and keeps manual builds available. This experiment does not change bundled weights or run when someone imports a file.

## Reproduce

Use Python 3.12, NumPy 2.3.5 and scikit-learn 1.8.0. Run in this directory. Only the first command with `--fetch` needs network access. It downloads the pinned public inputs and checks SHA-256. Omit `--record` to skip recording public download events for Vigil. Use empty working directories.

```sh
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1
python train.py /tmp/inputs /tmp/study --fetch --record /tmp/fetch.jsonl
python train.py /tmp/inputs /tmp/study --evaluate
python -m unittest discover
```

Use a separate test panel for subsequent model development. Keep all data from one source together, including adjacent windows and alternative grouping fields. Before accepting new sources, run the cross-partition normalized-title check with `python -c 'import entity_panel as p; print(sum(1 for _ in p.examples("/tmp/inputs")))' `. The panel uses public data with fixed adapters. It cannot measure discovery of the correct column roles in arbitrary raw files.

## Targets

* **Common groups** asks whether the latest two Monday UTC weeks share two groups with at least two usable readings per group and week. That is a preference for comparing repeated groups. The weekly reducer can still explain changing membership with two usable grouped rows on each side. The rule column here tests executability. The early column combines admission, student, and restricted fallback. Its agreement with the preference is partly mechanical.
* **Stability** checks executable comparisons. Remove one day from either week, repeat for every day and require the same nonzero direction each time with two rows remaining. The rule uses group recurrence. This separate outcome is a sensitivity test, not proof of a causal change.
* **Coverage** checks two observations of each label per 60/20/20 chronological partition without tied boundaries. The rule is exact by definition. In the conditional reference we intersect the student decision with that check. This represents support for manual review only.
* **Utility** takes only covered windows. Fit a one-feature classifier halfway between the training class means. It has to beat the training majority class separately on both later partitions. Only first-partition features enter the research predictor. The reference uses the complete-table readiness decision as a proxy. Neither target measures general forecasting ability.
* **Match** uses independent, already blocked Magellan pair labels. Compare normalized exact title, a rule requiring at least 0.5 title Jaccard and any corroboration, and a learned similarity score. An ID, a source label and the restaurant class never enter scoring. This measures pair reranking, separate from Studio's choice to offer a link review.

## Fitting and evaluation

Training, tuning and final evaluation use separate named datasets across 13 time series and six pair collections. The split lists in streams.py and entity_panel.py control partitioning, including when an upstream shard has a different name. Twenty-five input files are pinned in sources.json. Each chronological source supplies up to 4,800 rows in windows of 80 with a minimum of 60. Group options on the same window are correlated. Always inspect individual sources, class counts and precision before interpreting aggregate accuracy.

The first head uses class-balanced logistic regression. Additional rounds try nearest opposite-class contrastive pairs, hard negatives identified by leaving out a training source, soft-target distillation from randomized trees, task-specific decision thresholds, quadratic interactions, deeper trees and stronger teacher weighting. All adjustments fit training data or use tuning scores. The best per-task coefficients are retained. Stop after two rounds without a cumulative one-point improvement in mean best balanced accuracy on stability, utility and match, once the required stages have run, with a nine-round ceiling. Common groups and coverage are separately reported controls.

The training command writes tuning.csv and research.json. Evaluation reads those frozen coefficients and produces test.csv, decisions.csv and speed.csv. Timing covers warm Python scoring with features prepared. Coefficient bytes exclude allocations, feature extraction and process memory. Ranking and profile measurements require a separate native replay. Do not promote a checkpoint from tuning results or from agreement with a rule that also defines the label.
