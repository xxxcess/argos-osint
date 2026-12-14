# Fleetworks real-data evaluation set v1

Reserve these eight public snapshots for final evaluation. Keep all files here out of
training, calibration, synthetic template design, prompt tuning and checkpoint selection.
The collection contains 4,668 source rows and 17 questions. It measures exact factual
answers on small, varied tables. It cannot by itself establish large-file throughput,
ranking quality, free-form explanation quality or prior exposure in third-party models.

See [product readiness](../../docs/wiki/concepts/product-readiness.md) for the separate installed investigation and resource measurements.

| Snapshot | Rows | Evaluation focus |
| --- | ---: | --- |
| Palmer penguins | 344 | Missing measurements and species groups |
| Seattle weather | 1,461 | Calendar filters and extremes |
| OurAirports | 479 | Facility types, incomplete elevations, quoted coordinates |
| NOAA global carbon dioxide | 564 | Monthly thresholds and changes |
| Cushing WTI crude oil | 1,002 | Negative values and irregular dates |
| World Bank population | 325 | Country groups and integer totals |
| World Bank GDP | 325 | Monetary thresholds and country-year joins |
| USGS seismic events | 168 | Timestamps, spatial fields and absent reports |

## Offline use

Run from the repository root with Python 3 and its standard library.

```sh
python3 -B tools/dataset-evaluation/evaluate.py
python3 -B -m unittest discover -s tools/dataset-evaluation
```

The first command verifies snapshot hashes, schemas, counts and 17 frozen reference
answers using independent SQL calculations. It does not run Fleetworks or award a
model score. The second command also tests rejection of altered files and malformed
submissions.

Freeze the candidate and its settings before exposing it to any holdout data.
Give it only the questions in [tasks.json](tasks.json) and the named CSV files
under `snapshots/`. Each dataset ID is the CSV stem. Keep the grader isolated.
Record the run ID, checkpoint hash, evaluation revision, settings and responses.
Use the same question and computation budgets across candidates. Score once for
a release decision. If these cases influence development, retire them from final
evaluation and qualify the next release on a fresh holdout.

Provide one JSON object keyed by task ID. Answers are exact JSON numbers or
case-sensitive strings as requested. Use null for abstentions. A partial example follows.

```json
{"carbon.threshold": null, "events.filter": null}
```

```sh
python3 -B tools/dataset-evaluation/evaluate.py --score answers.json
```

Missing answers count as unanswered and remain in the denominator of 17. Unknown IDs,
duplicate keys, non-finite values and invalid types fail validation. The score command
reports counts without disclosing reference answers. Unsupported analyses may be
recorded as unanswered. For example, the join question requires two source tables.

## Provenance and reuse

[manifest.json](manifest.json) records the original publisher, credit, license, pinned
source file, original and derived SHA-256s, selection rules and schema for each CSV.
Preserve the manifest and credits when redistributing data. Exports retain source order
and use UTF-8, comma delimiters, minimal quoting and LF endings. Snapshot dates and
values are fixed, even where publishers subsequently revise records. These tables are
independent extracts with no publisher endorsement or warranty.

- Palmer Station Antarctica LTER and Horst, Hill and Gorman's [palmerpenguins](https://allisonhorst.github.io/palmerpenguins/) use [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/).
- World Bank, World Development Indicators, [total population](https://data.worldbank.org/indicator/SP.POP.TOTL) and [GDP in current US dollars](https://data.worldbank.org/indicator/NY.GDP.MKTP.CD) are used under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Both are country and year subsets.
- [OurAirports](https://ourairports.com/data/) dedicates its data to the public domain.
  DataHub formatting for airports, WTI and population uses [ODC PDDL 1.0](https://opendatacommons.org/licenses/pddl/1-0/).
- See the source policies for [NOAA GML](https://gml.noaa.gov/about/disclaimer.html), [USGS](https://www.usgs.gov/information-policies-and-instructions/copyrights-and-credits), [EIA](https://www.eia.gov/about/copyrights_reuse.php) and [U.S. government works](https://www.usa.gov/government-copyright). Seattle weather excludes the synthesized weather label. USGS records include only the reporting network `us`.
