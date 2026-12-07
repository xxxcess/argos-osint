# Dataset Intelligence

[Code route](index.md) · [Storage](storage.md) · [BBK](bbk.md) · [Native verification](native-verification.md)

`@tag:dataset-analysis`

## Analyze a dataset

Connect an Embedded workstation. Open **Data** to import a CSV or analyze the Actors catalog or a BBK collection or session. Open any analysis app from **Apps** and choose a source. Select the fields you want to analyze and supply a group, order, or target field where the app requires one. A CSV is the only external input.

**Run this stage** requires the completed steps before the selected stage. **Continue pipeline** works through Publish for the selected lens. **Run full analysis** evaluates all eligible lenses. Each receipt shows rows read, known source coverage, elapsed time when a stage ran, and skip or failure details. Open evidence in the finding to see its authorized source row. Use **Jobs** for progress, cancellation, retry, and reopening a saved run.

| Lens | Produces |
| --- | --- |
| Spectrum | Field types, missingness, bounded cardinality and distributions, standardized numeric features, and complete-case PCA when the leading axis qualifies |
| Sentinel | Quality findings, duplicate observations, leakage indicators and robust outliers |
| Resolve | Ranked reviewable pairs and candidate links using comparable fields and deterministic similarity |
| Nexus | Bounded recorded or shared-attribute links, node metrics and paths |
| Ensemble | Group profiles and numerical comparisons using an explicit grouping field |
| Pulse | Ordered observations and temporal baseline evaluation where the selected order and history qualify |
| Oracle | Outcome baselines and eligible held-out model evaluation using an explicit target |

## Source and storage boundaries

The workstation gets typed operations over the companion’s private IPC. Every operation uses the current registered native authority. A run stores the authorized source key, immutable revision, field choices, algorithm revision, and Jobs origin. Distributed supplies no analysis route.

CSV data is hashed and sent in bounded chunks. Import validates UTF-8, header uniqueness, delimiter and row widths. Pick a delimiter to resolve ambiguous headers. The companion removes the temporary transfer after validation, and stores parsed original cell values with logical source row IDs in SurrealDB. Repeating identical bytes and parsing options on the same workstation returns the same revision. The declared transfer maximum is 1 GiB. A bounded parser, staged disk checks, and an owner-specific collection cap also apply.

The Actors adapter reads active canonical catalog rows under the catalog revision. BBK reads workstation-owned session summaries or fields from closed turns pinned through a turn number. Source fields are allowlisted. Bomb placement, board state, action candidates, unreleased decisions, policy internals, and RNG never enter these analysis records. Downstream recomputation is tied to the same source revision. An obsolete mutable-source revision can require a fresh selection.

SurrealDB schema 18 adds analysis records without rewriting existing Actor or BBK tables. The companion reuses the Jobs outbox and existing native worker. Its analysis lane shares the bulk permit with other maintenance work. Checkpoints update under delivery leases, and final publication commits with job completion. Retries keep completed stages and replay only unfinished work. Derived records belong to the owning workstation and job history.

## Scope and evidence

The engine reads at most 4,096 ordered rows and 16 MiB of field values. Each reported count describes its observed window. A prefix window with limited coverage carries explicit sampling context. Group and relationship outputs also record local caps. Shared attributes and similar records produce candidate observations, while recorded edges require source identifiers. Nexus uses bounded Rust traversal.

Verify recomputes candidate findings over the pinned window and checks cited row IDs. It preserves the distinction between observed values, estimates, inferred relationships, unsupported inputs, and rejected results. Publish records a deterministic summary. The analysis pipeline is available with backend inference disabled. With inference enabled, **Ask Assistant** on a completed analysis job can explain bounded facts from that job's verified publication.

## CPU model qualification

Oracle can fit a small numeric regression network on an eligible CSV with an explicit numeric target and one to eight selected numeric features. It requires complete coverage within the analysis window and rejects repeated feature vectors and direct or affine target copies. It keeps deterministic training, validation, and test partitions, and learns scaling on the training partition. A model must beat both the training-mean and fitted linear baselines by at least five percent RMSE on validation and test. The receipt records the method version, parameter hash, held-out errors, and source evidence. Training runs inside the Oracle job without a GPU or a model download.

Oracle uses a separate held-out majority baseline for eligible categorical targets. It preserves group and time boundaries when selected and uses completed session-level observations for BBK. Pulse evaluates temporal baselines against later observations when its ordered field and history qualify. Actor catalog rows provide static records.

## Verification

Run the scoped analysis tests on the shared agent graph. Embedded tests use isolated local storage and synthetic data.

```sh
ARGOS_SURREAL_MODE=embedded ARGOS_SURREAL_REQUIRED=1 \
  python3 scripts/agent_cargo.py test --locked -p argos-osint-core --features embedded \
  --lib analysis
python3 scripts/agent_cargo.py test --locked -p fleetworks-contracts analysis
python3 scripts/agent_cargo.py test --locked -p argos-osint-core --features embedded \
  --lib analysis::qualified_mlp::tests
python3 scripts/fleetworks_verify.py native-ui --agent --list-scenes
```

The Linux native CI lane runs the real private IPC parity harness and captures the production Rune views at 1280×800 and 640×480. Keep the source revision, workflow run and artifact together when reporting results.

The opt-in benchmark reports imported bytes, elapsed time and peak resident memory for a generated CSV. Set `FLEETWORKS_ANALYSIS_BENCH_BYTES` from 1 KiB to 1 GiB according to available storage.

```sh
FLEETWORKS_ANALYSIS_BENCH_BYTES=33554432 \
  python3 scripts/agent_cargo.py test --locked -p argos-osint-core --features embedded \
  --lib storage::analysis::tests::csv_import_resource_measurement \
  -- --exact --ignored --nocapture
```
