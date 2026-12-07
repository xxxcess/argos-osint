# Dataset Intelligence

[Code route](index.md) · [Storage](storage.md) · [BBK](bbk.md) · [Native verification](native-verification.md)

`@tag:dataset-analysis`

## Analyze a dataset

Connect an Embedded workstation and open **Data → Datasets**. Choose a stored dataset or import a CSV. Open the Actors catalog or an authorized BBK collection or session from its Data entry point. Open **Workstation Status → Apps** to launch BBK.

The file picker previews tentative products from the column headers. After import, the dataset profile reads the stored revision and updates **Possible products** as it finds usable columns and roles. The progress count shows how much of the stored source has been profiled. A recommendation names the data that qualified it. Products that need a role explain the missing input. Select a product, review the proposed fields and build it. Confirm the target yourself for Oracle.

The product workspace shows the plan and receipts. Select a **Ready** product to open its findings in a modal. Open evidence in a finding to inspect its authorized source records. Use **Jobs** for progress, cancellation, retry, and reopening a saved run. **Run this stage** requires the completed steps before the selected stage. **Continue pipeline** works through Publish for the selected lens. **Run full analysis** evaluates all eligible lenses within the selected scope.

| Lens | Produces |
| --- | --- |
| Spectrum | Field types, missingness and numeric statistics. Bounded distributions and PCA when the full source fits their analysis budget |
| Sentinel | Quality findings, with bounded duplicate, leakage and outlier checks |
| Resolve | Ranked reviewable pairs and candidate links using comparable fields and deterministic similarity |
| Nexus | Bounded recorded or shared-attribute links, node metrics and paths |
| Ensemble | Group profiles and numerical comparisons using a grouping field and an optional measure |
| Pulse | Ordered observations and temporal baselines where the history qualifies, with weekly rollups for large dated sources |
| Oracle | Outcome baselines and eligible held-out model evaluation using an explicit target |

## Source and storage boundaries

The workstation gets typed operations over the companion’s private IPC. Every operation uses the current registered native authority. A run stores the authorized source key, immutable revision, field choices, algorithm revision, and Jobs origin. Distributed supplies no analysis route.

CSV data is hashed and sent in bounded chunks. Import validates UTF-8, header uniqueness, delimiter and row widths. Pick a delimiter to resolve ambiguous headers. The companion removes the temporary transfer after validation, and stores parsed original cell values with logical source row IDs in SurrealDB. Repeating identical bytes and parsing options on the same workstation returns the same revision. The declared transfer maximum is 1 GiB. A bounded parser, staged disk checks, and an owner-specific collection cap also apply.

The Actors adapter reads active canonical catalog rows under the catalog revision. BBK reads workstation-owned session summaries or fields from closed turns pinned through a turn number. Source fields are allowlisted. Bomb placement, board state, action candidates, unreleased decisions, policy internals, and RNG never enter these analysis records. Downstream recomputation is tied to the same source revision. An obsolete mutable-source revision can require a fresh selection.

The companion reuses the Jobs outbox and native worker. Its analysis lane shares the bulk permit with other maintenance work. Checkpoints update under delivery leases, and final publication commits with job completion. The shared profile belongs to the owning workstation and pinned source revision. Reopening that revision resumes or reads the same profile. Product runs retain their own field choices and job history.

## Scope and evidence

Profiling and full-source reducers scan the pinned SurrealDB records in bounded pages. A large-source statistical output reports its scanned and eligible populations separately. It retains the methods and coverage of the actual result. Algorithms that still use a 4,096-row or 16 MiB input window report the window and their local limits. Shared attributes and similar records produce candidate observations, while recorded edges require source identifiers.

Verify checks candidate findings and cited row IDs against the pinned revision and recorded coverage. It preserves the distinction between observed values, estimates, inferred relationships, unsupported inputs, and rejected results. Publish records a deterministic summary. The analysis pipeline is available with backend inference disabled. With inference enabled, **Ask Assistant** on a completed analysis job can explain bounded facts from that job's verified publication.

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
python3 scripts/agent_cargo.py test --locked -p argos-api-host --features embedded \
  --test http_ipc_parity analysis_jobs_publish_over_embedded_ipc_and_survive_restart -- --exact
python3 scripts/fleetworks_verify.py native-ui --agent --list-scenes
```

For an installed-app walkthrough, select **Workstation → Choose folder → Add folder** and use a new empty directory. Start Embedded there and open **Data → Datasets**. Try a synthetic CSV with `event_time,region,carrier,shipment_id,delivery_minutes,final_status`, 12 dated weeks and four carriers. Put a measurable change in the last week's records beyond row 4,096. Check the tentative options before import, the profile's row counts, and the reasons for the recommended and available products. Build the trend brief, inspect the last week's evidence, and reopen the product after restarting Embedded in the same folder. Check **Apps** for the BBK launcher.

The Linux native CI lane runs the real private IPC parity harness and captures the production Rune views at 1280×800 and 640×480. Keep the source revision, workflow run and artifact together when reporting results.

The opt-in benchmark reports imported bytes, elapsed time and peak resident memory for a generated CSV. Set `FLEETWORKS_ANALYSIS_BENCH_BYTES` from 1 KiB to 1 GiB according to available storage.

```sh
FLEETWORKS_ANALYSIS_BENCH_BYTES=33554432 \
  python3 scripts/agent_cargo.py test --locked -p argos-osint-core --features embedded \
  --lib storage::analysis::tests::csv_import_resource_measurement \
  -- --exact --ignored --nocapture
```
