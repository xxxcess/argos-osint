# Fleetworks synthetic dataset generator

Use this offline tool to exercise Dataset Studio on new CSV structures, compare
analytical results with known facts, and build synthetic training inputs. Python
3.12 and the standard library are sufficient. No model, service or network is required.

See [Dataset Intelligence](../../docs/wiki/code/dataset-analysis.md) for runtime behavior and [product readiness](../../docs/wiki/concepts/product-readiness.md) for the independent evaluation goals.

## Try a single investigation

Run from the repository root. Use a fresh destination for every command.

```sh
tool=tools/dataset-scenarios/generate.py
python3 -B "$tool" one 19 --out .agent-scratch/hybrid
python3 -B "$tool" one 1 --rows 2304166 --width 8 --out .agent-scratch/large
python3 -B "$tool" one 17 --width 200 --out .agent-scratch/wide
```

Import only `data.csv`. Case 19 has two simultaneous leads, a shift in weekly means
and repeated entity/code pairs. Check the result against `answer.json` after the run.
Its fields list maps the analytical roles and logical types to actual headers. Use
the map to specify a scope for a directed test. Hide it for autonomous exploration.

V1 assigns each ID from 0 through 99,999 a fixed schema, row order and seed. An
override creates a related stress case and must stay in its original partition.
Single-case generation supports 16 to 10 million rows and up to 256 columns.
The minimum width depends on the question. Tables wider than the current 64-field
Studio limit are flagged in the answer key and intended for external stress tests.
CSV output streams one row at a time. Exact key, pair and conflict counts can
require memory proportional to distinct keys. Use the trend or change families
for bounded-memory tests with millions of rows.

## Generate the corpus

```sh
# Generate and hash every CSV. Retain the summary and three separate JSONL answer files.
python3 -B "$tool" corpus --workers 4 --out .agent-scratch/corpus

# Keep just one training shard as physical CSV files and a separate train.jsonl.
python3 -B "$tool" corpus --split train --start 0 --stop 1000 --keep-csv --out .agent-scratch/train-0

# Exercise round trips, leakage controls, output safety and independent facts.
python3 -B -m unittest discover -s tools/dataset-scenarios
```

Ranges include the start and exclude the stop. The default run covers 100,000 IDs.
It streams each CSV through SHA-256, calculates answers and discards the CSV bytes.
Use `--keep-csv` to retain all or part of the corpus. Budget several GB and 100,000
files for a complete export. A key's `file` is relative to `inputs/`. Each CSV uses
UTF-8, commas, LF, conventional quoting and empty cells for missing values. Read
records with a CSV parser because some quoted notes span multiple lines. A single ID
recreates the matching bytes with `one` without overrides. To reproduce CI use the
same Git revision and Python 3.12. Existing output directories are refused and
partial exports stay in temporary storage until the run completes.

## What varies

There are 5,000 cases for each of 20 analytical patterns. Ten domain vocabularies
each appear 10,000 times. They provide field names and units for common mathematical
patterns, with no claim to simulate real economic or physical processes.

| Case ID modulo 20 | Conditions | What to check |
| --- | --- | --- |
| 0, 6 | Ordered trend, weekly cycle | Direction after ordering, weekday profile |
| 1–5 | Within-group shift, composition shift, flat control, skipped week, sparse period | Counts, overall and group means, gap length |
| 7–9 | Spike, group-specific missing data, duplicate key | Extreme record, null counts, repeated keys |
| 10–13 | Repeated pairs, conflicting codes, many-to-many edges, tree | Pair support, inconsistent entities, edge counts, roots |
| 14–16 | Target copy, post-cutoff date, comparison flag | Disagreements and observations after cutoff |
| 17–18 | Affine relation, group separation | Slope and intercept, group means |
| 19 | Simultaneous time shift and repeated identifier pair | Both findings can coexist |

CSV widths span 2 to 64 fields by default. The versioned role combinations vary the
counts of dates, timestamps, integers, decimals, binary outcomes, booleans, IDs,
categories, ordered levels, mixed values, free text, spatial coordinates and other
logical types. Headers can be descriptive, readable labels or opaque field codes.
Rows can be in time order, reversed or interleaved. Optional features include related
measures, nested groups, multi-value tags, Unicode, commas, quotes and missing values.

The structural check sorts the declared logical types with multiplicity and hashes
that list. It ignores spelling, column order, seeds, family names, row counts and
values. Each optional type appears more often than the corresponding maximum in
the core fields, making its inclusion identifiable from counts alone. A separate
check hashes sorted role/type pairs. The corpus fails on repeats or duplicate CSVs.
These measures capture schema variation. The number of distinct statistical
mechanisms is much smaller, and Studio may infer fewer types than the generator.

## Keep training and evaluation separate

| Partition | Count | Domain vocabulary |
| --- | ---: | --- |
| Train | 80,000 | Logistics, retail, weather, energy, transport, agriculture, manufacturing, education |
| Calibration | 10,000 | Water |
| Synthetic test | 10,000 | Telecom |

Use only `--split train` for fitting. Keep answer keys, file paths, ID, split and role
metadata out of model features. Reserve calibration for thresholds, and score the
frozen candidate on test once. Every synthetic split shares the same 20 families.
The held-out vocabularies and type combinations test schema transfer within these
families. They do not establish generalization to unknown mechanisms.

The generator has no input-data option. The [real evaluation collection](../dataset-evaluation/README.md)
is independent and contains no synthetic rows. Never feed it to training or use
its scores to choose thresholds. Keep the grading code outside model context.

The [previous policy audit](previous-policy.md) shows why simultaneous signals and
controls matter. These new answer keys describe measurable facts. They are not
Deep Sets logits or verified product receipts. The [sampled policy lifecycle](sampled-policy.md) connects the generator to the Rust planner, enforces the splits and evaluates frozen weights separately. Generation and training leave installed models unchanged.
