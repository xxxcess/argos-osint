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

Run the split auditor before scoring. Include development manifests and cases
that cover the source, entity, time-period and device-session groups. Give
sealed cases unique IDs across all input files and preserve their references
to original source digests.

```sh
python3 -B tools/dataset-evaluation/audit_splits.py \
  --dev tools/dataset-evaluation/manifest.json /private/development-cases.json \
  --sealed /private/sealed-panel.json
```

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

## Publication and restart gates

The changed manifest digest requires a new seal. The proposed minimum per
lens and mode is 63% verified, independently correct neural publications
over **all supported cases**, combining the existing 90% admission and 70%
conditional selection targets. The initial neural selection must pass
verification and match the publication's ordered fields and lens. Rule
fallbacks still count toward product yield. The first failure counts
distinguish empty admission, missing field combinations, missed selections,
verification, publication and restart failures.

Unsupported publications on any panel case fail qualification. Count a
neural publication only when it matches the independently allowed and
verified initial winner. Publications on ambiguous cases still require a
predeclared acceptable product, independent verification and exact recovery.
Negative cases count as correct abstentions when the policy abstains or
selects an allowed non-neural product.

Each case can contain distinct published results. Reusing a stable result ID
within the case or reissuing the same evidence digest for the same action and
producer is a duplicate publication and fails qualification.

Every valid publication must reopen. Record its stable
`result_id` and `result_sha256` over canonical persisted evidence. After
restarting the worker, read that evidence from storage and populate the
publication's `restart` object with the observed `result_id`, `result_sha256`,
`input_sha256`, and distinct `before_session` and `after_session` process
identities. Missing or inconsistent evidence fails the gate. The independent
evaluator owns these measurements and keeps the raw receipts.

For a side-by-side comparison add `--v1 /private/v1.json --rules /private/rules.json`
to the scoring command with the challenger as `--outcomes`. Seal the
nonnegative integer `continuation_budget` in the panel and record the same
value in each outcome file. Use the frozen rules configuration hash as
`checkpoint_sha256` for a rule-only run. Compare product yield, fallback
counts and restart recall across policies. The neural qualification gate
applies only to neural candidates. The bundled v1 model remains unchanged.

## Inspect field ambiguity before sealing

The offline sampled trainer's diagnostics sidecar includes
`selection.recognition.comparisons`. Each lens shows its original proposal
and up to two alternatives using zero-based field indices in proposal order.
Change Investigation holds the date and group fixed and varies the measure.
Entity Link Review uses the next strongest pairs that pass its evidence
checks. Compare plan rejection, joint eligible rows and sampled observation
readiness. Alternatives never enter the scorer, verification pipeline or
publication list. Keep these diagnostics separate from measured admissions.

## Recovered yield

Use `recovered_product_yield` for the fraction of supported tasks with at
least one independently correct, verified product recovered after restart.
`recovered_neural_yield` additionally requires a recovered neural publication
matching the verified neural selection. A restored fallback cannot repair a
missing neural receipt. Each task contributes at most once. For compatibility
`end_to_end_yield` and `verified_neural_yield` retain their pre-restart
meanings. Every valid publication must still pass the separate restart gate.
