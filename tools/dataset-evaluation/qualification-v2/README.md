# Sampled Dataset Studio qualification

The public [manifest](manifest.json) freezes the proposed evaluation protocol
and records the eight legacy snapshots for regression. The panel currently
awaits independently labeled data. Running the evaluator without private
inputs reports `not_qualified` with unavailable denominators.

## Seal a panel

Have the evaluator reserve source families, entity families, and time blocks
before development tuning. Keep correlated slices and versions in one
dependency cluster, including reviewed cross-registry overlap. Use two
independent positive source families per lens and challenging negative cases.
The proposed sources in the manifest are leads. Check license, suitability
and coverage before adopting them. Freeze both reviewers' labels and the
independent numerical or identity oracle before viewing predictions. Any
panel opened during development becomes regression material.

Keep the panel, data, labels and measured outcomes with the independent
evaluator. Its panel JSON uses the protocol manifest's schema and has
`status: "sealed"`, `protocol_sha256`, `oracle_version`, a `sources` object
and a `cases` array. Each source records `url`, `release`, `retrieved_at`,
`license`, `schema_version` and `original_sha256`. Record the original
question, answer tolerances, transformation code, exclusions, label
rationale, reviewer decisions, and split/overlap receipts in the evaluator's
records. Each case supplies these scoring fields.

- `id`, `source`, `family`, dependency `cluster`, `partition: "sealed_test"`,
  and the exact processed `input_sha256`.
- `mode` is `autonomous` with an empty `transformations` array for an untouched
  source table, or `assisted` with an explicit list of scopes, field changes,
  typed decodings or other transformations.
- `label` is `supported`, `correct_abstention`, `unsupported_product`, or
  `ambiguous`. A supported case includes one preferred sampled `lens` and
  `acceptable_neural` choices. Other cases use a null lens and an empty
  neural choice set. `acceptable_products` can include appropriate rule or
  continuation results. Each choice has `lens` and an ordered `fields` list
  identifying its roles.

For each candidate and comparator, freeze the checkpoint, binary, revision,
recipe and budget before running the sealed cases. Use one initial decision
opportunity per case, the same source records and authorized continuation
budget. Only send the table to the autonomous selector. Cache admitted
candidate identities and selection receipts, and use the registered worker
to capture actual source-verified durable publications. Independently
recompute outcomes for all claimed products.

## Score a frozen run

The outcome JSON supplies `panel_sha256`, `checkpoint_sha256`,
`trainer_sha256`, `source_commit` and one outcome per case. Each outcome has
`id`, `input_sha256`, an `admitted` list of action identities, the initial
`selection` (or null), and a `publications` list. A selection adds
`producer` (`neural`, `rule` or `verified_findings`) and `verified`
(true, false, or null if verification was not run). Every durable publication
includes its action identity, `producer`, `verified` and the independent
oracle's `oracle_passed` result. Keep stale, blocked and cancelled attempts
in the worker evidence outside the published list.

```sh
python3 -B tools/dataset-evaluation/qualification.py \
  --panel /private/sealed-panel.json --outcomes /private/frozen-results.json
```

The report separates autonomous and assisted results and gives admission
recall, conditional neural selection recall and verified publication yield
by lens and family. It reports task support, precision, abstentions,
verification, redundancy and fallback contributions. Missing support
produces a null rate. Intervals resample dependency clusters and use a
separate exact cluster endpoint bound for unanimous results. Compare
synthetic qualification, durable publication, package identity and installed
activation through their own gates.
