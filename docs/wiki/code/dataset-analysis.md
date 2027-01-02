# Dataset Intelligence

[Code route](index.md) · [Storage](storage.md) · [BBK](bbk.md) · [Native verification](native-verification.md)

`@tag:dataset-analysis`

Dataset Intelligence is the Embedded data intelligence workflow in [Fleetworks](../concepts/product-identity.md). A learned policy can rank eligible exploration. The companion computes and verifies results, and the optional Assistant explains permitted evidence. Dataset Studio and BBK Studio have separate inputs and navigation. [Qualification and readiness](../concepts/product-readiness.md)

## Analyze a dataset

Connect an Embedded workstation and open **Workstation → Data**. Choose **Imported datasets** or press Command+F (Ctrl+F on Linux) to focus the name filter. Search covers the loaded catalog of up to 100 imported CSVs. Choose **Revision & schema** to inspect a dataset or **Open in Studio** for guided analysis. The source cards also open the permitted Actors, BBK history and Vigil observations views. Use the BBK or Vigil product rail entry to open its standalone app.

**Open guided analysis** previews the lenses suggested by the completed profile. The first run confirms the available choices for this revision. Follow **Ingest**, **Understand**, **Explore**, **Verify** and **Products** for each lens. The stages show what was read, which fields were used, what changed and how the result was checked.

Use **Previous results** to reopen an earlier lens in the same sequence. **Return to current lens** restores your place without submitting another job. When reopening a sequence, Studio follows the recorded job links back to published results for the same profile and dataset revision. If a result is unavailable, retry the read. Starting another analysis is a separate action.

From a CSV or Actor dataset profile, open **Laboratory** to review the seven primitive lenses for the saved revision. Titles, coverage, and ready, unsupported or pending states come from the authorized profile or retained run. **Open** shows the lens and its available controls. **Run all lenses** reuses the explicit run review for the same source. The Laboratory preserves the current dataset revision across entry and return. BBK datasets offer their supported reports and saved evidence directly from the profile.

The Studio investigation workspace keeps **Ingest**, **Understand**, **Explore**, **Verify** and **Products** on one horizontal rail. Findings and source controls sit above the visual. Search for a finding or use Previous and Next. On compact screens, expand **Findings & sources** to choose a result. Use **Group by** to switch among saved comparisons. A filter only changes which groups appear. Select a chart mark, graph connection or table row to expand the evidence below the visual. The calculation, limits and available source records refer to the pinned revision. **Back to analysis** returns focus to the selection. **Focus** hides the wide finding controls.

For compatible field distributions, choose **Compare fields** to see counts on one scale. The button shows the number of fields. Identical displayed counts share a series. Different counts appear separately, aligned by category or exact bin boundaries. Select a field name for its individual evidence. Equal counts do not establish that the same records contributed to each field. Save the current stage and finding with **Save place**, and choose **Resume saved place** to return. **More** provides the supporting run and navigation controls.

Choose **Import CSV** to select a file. Review the detected columns, delimiter and tentative products before selecting **Import dataset**. In Dataset Studio, **Dataset profile** shows the profiled count and columns for the stored revision. **Recommended products** updates as the profile finds usable columns and roles. Expand **Other products** to see additional products, including those that need input. Unavailable products are hidden and saved outputs remain accessible. Select **Build recommended product** to review its fields, roles, method, and coverage. Edit the choices or select **Confirm and build** to submit them. **Cancel** closes the draft and leaves active work intact. Individual product Build buttons use the same review. Confirm the target yourself for Oracle.

The originating button shows its own job as it queues, builds, verifies, and publishes. Select **Ready · View product** to open that job's **Overview** and **Evidence**. If it fails, **Review and retry** opens the previous configuration. Overview uses the result's data shape to show a distribution, comparison, trend, or small relationship graph. Select a chart mark or edge to open associated evidence. Both views retain the pinned revision and rows scanned. For a saved result that predates chart values, open its table or use **Open analysis setup** to build an updated product from the same scope.

**Open runbook** opens a private exploration for a completed profile. Select **Initialize**, **Explore**, **Verify**, or **Publish** to review available steps, their saved receipts, and the evidence. **View job** opens the matching job. **Return to runbook** restores the exploration when it is still loaded for that job and dataset revision. The Embedded companion includes Fleetworks Dense, a Deep Sets model for compatible Change Investigation and Entity Link Review recommendations. The profile supplies field summaries and candidate-pair evidence. Eligibility comes from the saved schema, coverage, and role checks. The rules baseline covers configurations outside the model's scope. The companion can load another validated checkpoint from `models/analysis-deep-sets.json` in the Embedded state root. The exploration records the policy version and opens the verified product when publication succeeds. In Guided Analysis, use **Next** to review questions about a saved result, then **Next lens** to continue the same revision. Select a lens to start one follow-up from the verified publication. The list contains only eligible choices. Older companions without lens selection show **Continue exploration** instead. The last source-profile slide and the finding and verification panels link to the next saved stage when available. A journey covers up to three lenses, with each continuation started by the operator. Return to the same dataset revision to reopen its latest run.

When the registered Embedded companion advertises `analysis-exploration-roadmap-v1`, **Exploration roadmap** shows the admitted lens, its field roles, footprint and remaining lens slots. It also shows eligible follow-ups and the latest saved source verification. **Review next lens** opens the existing choice view. Starting a follow-up still uses the original Jobs admission, pinned profile and published predecessor.

**Field relationships** shows bounded comparisons from the same saved profile. Numeric edges report the Pearson correlation of the profiled bin centers and their joint coverage. Repeated link candidates report corroborating blocks observed in the bounded joint sample, including conflicting mappings. These comparisons require separate source verification. Completed Entity Link Review jobs can open their own authorized record evidence. A run without saved relationship provenance can still be reopened, with manual field inspection available in the normal profile stages. Legacy exploration requests keep their original wire shape.

For CSV profiles with more than 256 rows, Embedded uses a separate [sampled Deep Sets checkpoint](../../../services/api-host/models/analysis-sampled.json). It combines full-column statistics with the 256 smallest stable row-ID hashes, joint coverage, sketch overflow, pair recurrence and recent week balance. Sampling affects plan choice only. The normal analysis, verification and publication stages retain their own coverage. A sampled choice records the sample size, population and the checkpoint digest prefixed with `deep-sets-sample-v1` or `deep-sets-sample-v2`. Missing evidence, invalid weights or abstention leave the rules available. An older profile without the latest two week counts cannot receive a learned change recommendation until profiled again. The complete-profile override does not supply sampled weights.

Completed CSV profiles use the observed values to propose fields before ranking. Numeric measures with variation are preferred over binary flags and unique integer counters. When more than one date field qualifies, comparison dates with stronger support in the less populated week rank first. Dates do not double as categorical groups. Field names still help break ties and protect explicit outcome choices.

The Embedded companion's startup option `--studio-proposals 3` lets the learned ranker consider up to three validated field configurations per eligible lens. The default is `--studio-proposals 1`. After switching modes, new recommendations use a profile keyed to the active mode. Review any open build draft again. Committed submissions recover their original result under either mode. Enable `RUST_LOG=warn,fleetworks::studio=debug` in the companion launch environment to capture candidate IDs and rejection stages.

Set `--studio-decoding` at Embedded startup to `baseline` (the default), `calendar`, `numeric`, or `calendar-numeric`. The decoding and proposal options can be set independently. `calendar` recognizes additional unambiguous calendar formats and leaves ambiguous dates such as `03/04/2026` undecoded. `numeric` recognizes safely grouped unitless numbers such as `1,234.50`. Currency, percentage, and magnitude suffixes remain source text. The combined mode enables both. New profiles and runs use the active decoding mode, and accepted requests still recover their original results after a mode change.

Automatic Entity Link Review considers field pairs across the full schema. It checks joint coverage, distinct co-occurring blocks of 2–24 records, consistency and how often values repeat together relative to independent assignments. At least one field must be textual. Copies, low-cardinality flags, long attributes, durations and nested batches can be poor identifiers. The 256-row sample may miss rare corroboration. Automatic discovery skips version tokens such as `v1.2` and fields explicitly labeled batch, lot, release or version. Unlabeled batches can still mimic entities. No proposed pair proves identity. Older profiles that lack complete link-value classification skip automatic pair ranking. Manual field selection and verification against the stored source remain available.

The native Embedded companion bundles [complete-profile weights](../../../services/api-host/models/analysis-deep-sets.json) and sampled weights at build time. Startup checks for a complete-profile override at `<state>/models/analysis-deep-sets.json` first. A missing file uses bundled weights. An invalid override disables complete-profile ranking for that session. The sampled policy activates independently. The sampled policy defaults to the compiled weights. An operator can [install, inspect, roll back or reset a sampled policy](../../../tools/dataset-scenarios/sampled-policy.md). Embedded checks the selected digest, qualification and inference probes at startup. A broken sampled installation falls back to the bundled sampled model. Offline training and CI artifacts do not update installed apps. After profiling, choose **Start exploration** or **Explore up to 3 lenses**. Open **Run details** and read **Policy** to distinguish a model decision from a rule or follow-up.

A verified predecessor can reorder remaining eligible plans. Changed weekly means favor Change Investigation. A paired change can lead back to Pulse for the same roles. Displayed missingness, flat weekly means or unresolved candidate links can lead to Sentinel. The receipt records `findings-based-v1`, the previous job and a fixed explanation. Unpublished or stale jobs cannot advance.

Use **Jobs** for progress, cancellation, retry, and reopening a saved run. **Run stage** requires the completed steps before the selected stage. **Build product** works through Publish for the selected product. **Run all lenses** evaluates the seven primitive lenses within the selected scope.

| Lens | Produces |
| --- | --- |
| Spectrum | Field types, missingness, numeric statistics, bounded distributions, and a principal component for a strongly correlated group of measures |
| Sentinel | Quality checks and possible anomalies across numeric fields |
| Resolve | Shared-value matches and possible links learned from repeated field combinations |
| Nexus | Bounded recorded or shared-attribute links, node metrics and paths |
| Ensemble | Group profiles and numerical comparisons using a grouping field and an optional measure |
| Pulse | Ordered observations, weekly summaries and eligible one-step forecasts |
| Oracle | Outcome baselines and eligible held-out model evaluation using an explicit target |

### Related evidence views

Studio ranks a small set of complementary views from the **already published** findings in the selected run and stage. The shared [visual discovery selector](../../../crates/fleetworks-contracts/src/visual_discovery.rs) groups semantic equivalents and prioritizes distinct analytical questions. The primary view remains selected; related results open the existing authorized chart and evidence surface rather than creating new computations or automatically starting another lens. Recommendations do not bypass the manual finding controls or the operator-started continuation. Estimated, inferred, unsupported or empty results do not become verified recommendations. Priority is a display preference, not model confidence. No new result, significance, relationship or source coverage is inferred by this selector.

### Discover patterns

**Patterns** opens first for a completed CSV profile with at least two fields and profiled rows. It compares up to the first 256 field summaries by populated count. When those counts tie, it compares lower bounds on distinct counts. Two fields with similar counts can contain very different values. Open a field to inspect coverage, then return to the same investigation. **Hide field patterns** keeps the regular guide available.

For a published Studio result, **Patterns** uses up to 256 published chart marks, table rows, links and findings. Choose **Charts and tables** for the complete product workspace. After selecting an observation, **Open full finding** resolves its current source and mark. **Return to Patterns** restores the path. One mark may summarize many rows. Choose **Open source** to inspect its original evidence under the current access checks.

**Orbit** centers the starting observation. Choose a linked match once to inspect its evidence and again to follow it. The previous two distinct steps appear in **Trail** as the investigation deepens. Select one to return and branch. The center expands the evidence in **Inlay**. Select a chart mark to make it the starting point. Arrow keys move focus among labels or marks. Enter and Space activate the focused item. Escape closes expanded evidence first.

A visible key identifies focus in gold, history in slate, evidence in teal, groups in periwinkle and pinned values in violet. **Pin for comparison** keeps one reference in this session. Only measurements in the same series share a scale. A difference compares the selected measurement with the reference in that order. Distinct-count lower bounds stay labeled as bounds. An expired reference has no value. **All groups and matches** exposes the full text controls, including choices omitted from the compact cloud.

In a pinned comparison, choose the violet or gold endpoint to open its evidence. Teal branches lead to nearby marks in the series. Choose one to change the selection while keeping the same reference and scale. At compact widths the endpoints sit above the chart. Escape collapses expanded evidence, then releases the pin before walking back through the path.

- **Window and Replay** use an ordered series with distinct timestamps. Move either endpoint to review the measured count and peak between them, including the endpoints. Earlier and Later step through the available observations. A missing value stays unavailable.
- **Set threshold** starts at the selected reading. Lower and Higher move through observed values. Next match follows another observation at or above the threshold. Distinct-count lower bounds do not qualify.
- **Pin group for overlap** is available in expanded evidence or under **All groups and matches**. Select a second group in the cloud or the group list. The counts show unique observation IDs only in A, shared, or only in B. Select a count to step through its observations. Back restores the comparison while the same group stays pinned. A chart mark can represent many CSV rows.

A sentence above the cloud explains the current group, starting point or highlighted match. It refreshes with the selection and disappears with an expired source. A change over time needs adjacent dated buckets from the same finding, series and unit. Other results can describe group membership or a shared identifier. Choose a different match to check it against the starting point.

The [local caption decoder](../../../crates/fleetworks-ui/src/discovery/caption.rs) uses a 9,728-parameter transformer with three passes through its shared block. It reads only categorical tokens. The view verifies its generated words against 33 allowed forms before inserting source labels, measurements and counts. Only verified word sequences are cached. User data stays out of the model and its training set. A failed check suppresses the sentence. Run `python3 -B tools/pattern-captions/train.py` with NumPy to replay every form offline. The [trainer](../../../tools/pattern-captions/train.py) documents regeneration. This check measures exact replay of the allowed forms. It does not measure general language understanding or change the Inbox assistant.

**Patterns** shows up to six neighborhoods at a time. Each groups records by kind, a repeated source ID or values and elapsed gaps above or below their within-kind median. Recurring groups need at least three members. **Rare leads** shows smaller groups separately. Select a group or a starting observation. Dated records retrieve strictly earlier observations. Undated records compare only with other undated records. No ordering is inferred from row position.

Use **Custom path** to prioritize timing, shared ID or comparable volume. The selected trait starts with eight times the weight of each other available trait. Require an exact shared ID to exclude unknown and different IDs. When several traits are available, mark an example or a counterexample to adjust the weights. Select **Follow match** to start from a related observation. **Back** retraces a step. Save one path to compare different directions. **Recenter** resets the camera. **Reset** starts over, clearing the path, saved path, guidance, filters and camera in this view. Hiding the panel preserves the current path. A different evidence scope starts with fresh controls. The original findings and model weights stay unchanged.

A matching kind contributes 25 points. The three weighted traits can contribute up to 75 more. Timing compares gaps to the previous distinct time within the same kind. Volume compares numeric values within that kind. Unavailable comparisons add no points. Scores describe similarity only. The [shared view](../../../crates/fleetworks-ui/src/discovery.rs) links the selected match and up to two other high-ranking observations. Use the right rail in Venture to inspect activity independently of the investigation. The glow, angles and spacing are illustrative.

### Learned findings in Studio

Use **Build product** to run the selected lens through Analyze and Verify. Embedded fits these small networks locally on complete revisions within the 4,096-row and 16 MiB analysis limits. The existing analyses remain available when a model lacks support. Each learned finding records its own model version and fit digest, separately from the policy that picked the lens. Verify recomputes the finding from the same revision. A successful replay establishes reproducibility only.

- **Sentinel** needs at least 160 rows and two eligible numeric fields. An autoencoder learns combinations of up to six fields from a stable training partition. A separate calibration partition checks reconstruction against a median baseline and sets the error cutoff. The chart shows unusual rows from the remaining review partition. A large error is a reason to inspect the original values.
- **Resolve** examines the first 512 rows and up to eight selected fields. A classifier learns recurring combinations and compares them with swapped values on separate rows. Suggestions require observed support in both directions. Inspect both cited records before deciding whether a pair is related. A compatibility score does not establish identity.
- **Pulse** needs an order field and a numeric measure with at least 40 regularly spaced observations. It uses the first 60% for training and tests one-step errors on two later periods. A forecast appears only when mean absolute error improves by at least 5% over repeating the last value on both periods. If grouped, it evaluates the largest eligible series.

### Combined products

The stored profile suggests these products as it accumulates evidence for their roles. Each builds as a distinct private Jobs run and verifies the result against the same SurrealDB revision.

| Product | Qualifying data and result |
| --- | --- |
| Change investigation | A dated field, categorical group, and numeric measure. Compares the latest two observed consecutive UTC weeks and shows eligible counts, within-group change, and the effect of changing group shares. Select one additional categorical field to break down the recurring group with the largest contribution. |
| Entity link review | Shared comparable attributes. Combines field quality, ranked candidate pairs, a side-by-side comparison, and the highest-ranked pair's bounded neighborhood. With selected prose, **Similar text for review** can surface additional pairs with source row links. |
| Model readiness | An explicitly chosen target. Shows target and split-key coverage, leakage checks, and the proposed holdout. When the order field is a prediction cutoff, the check screens date features whose populated values all come later. It reports feature coverage by target value and blocks evaluation until the future feature is excluded. A baseline is evaluated when the split qualifies. |

After source verification, the text review samples up to 12 rows and clips excerpts from one selected prose field at 384 bytes. It uses MiniLM when the local model is already loaded and falls back to word overlap. The saved **Inferred** review retains scores and source row references. Open both rows to compare IDs, amounts, dates, and conflicting wording before resolving identity.

## Source and storage boundaries

The workstation gets typed operations over the companion’s private IPC. Every operation uses the current registered native authority. A run stores the authorized source key, immutable revision, field choices, algorithm revision, and Jobs origin. Distributed supplies no analysis route.

Companions with `analysis-recommendations-v1` provide separate Recommend, ValidateBuild, Build and BuildStatus requests alongside the original analysis operations. Recommend and ValidateBuild read the completed profile without admitting product work. Build pins the validated recipe, canonical field roles, selected fields and profile revision in the same transaction as the Jobs request. BuildStatus looks up the original request and registration under the workstation's current authority. The saved publication names the exact job and configuration and records the verified input coverage.

The `analysis-exploration-v1` capability adds a pinned exploration run. Admission saves the graph context, eligible lenses, selection reason and versioned selection receipt with the analysis checkpoint. Recommendations carry the same receipt. It records which component chose the plan and where neural ranking stopped. The activation records the known requested and rejected identities, the artifact source, and SHA-256 digests for the bundled, staged, loaded and fallback artifacts. The receipt records the digest of the model that scored candidates separately, including when the rules selected the plan after the model abstained. Ranking counts describe admitted configurations, validated plans, available observations, scorer calls and threshold results without exporting raw cells or their fingerprints. A continuation driven by verified findings can select a plan before ranking runs. Exact request and job reads recover the receipt with the bound run and its stage and publication records. Revision lookup filters results under current workstation activity authority. Earlier records can lack selector provenance.

With `analysis-exploration-next-v1`, an explicit continuation refers to an authorized published run and its pinned profile. Its successor removes the completed lens from the saved eligible choices and submits a normal Jobs analysis. Repeated requests resolve to the same successor. The existing request status lookup recovers an interrupted submission.

With `analysis-exploration-lens-choice-v1`, the workstation can request one of the saved unused lenses by name. Admission revalidates that lens against the same source revision and completed profile. The saved context records the operator's choice and retains any other eligible lenses. A repeated choice resolves to the same job. A different choice for that predecessor conflicts once its successor has been accepted. An omitted lens keeps automatic selection.

CSV data is hashed and sent in bounded chunks. Import validates UTF-8, header uniqueness, delimiter and row widths. Pick a delimiter to resolve ambiguous headers. The companion removes the temporary transfer after validation, and stores parsed original cell values with logical source row IDs in SurrealDB. Repeating identical bytes and parsing options on the same workstation returns the same revision. The declared transfer maximum is 1 GiB. A bounded parser, staged disk checks, and an owner-specific collection cap also apply.

The Actors adapter reads active canonical catalog rows under the catalog revision. BBK reads workstation-owned session summaries or fields from closed turns pinned through a turn number. Source fields are allowlisted. Bomb placement, board state, action candidates, unreleased decisions, policy internals, and RNG never enter these analysis records. Downstream recomputation is tied to the same source revision. An obsolete mutable-source revision can require a fresh selection.

The companion reuses the Jobs outbox and native worker. Jobs enter analysis when their CPU, RAM, and disk reservations fit the shared host allowance. Checkpoints update under delivery leases, and final publication commits with job completion. The shared profile belongs to the owning workstation and pinned source revision. Reopening that revision resumes or reads the same profile. Product runs retain their confirmed field choices and job history.

## Scope and evidence

Profiling and full-source reducers scan the pinned SurrealDB records in bounded pages. A large-source statistical output reports its scanned and eligible populations separately. Chart values, counts, units, and evidence references are stored with the verified findings. For large distributions beyond the bounded distinct-value tracker, Spectrum retains numeric summaries and coverage tables. Algorithms that use a 4,096-row or 16 MiB input window report the window and their local limits. Shared attributes and similar records produce candidate observations, while recorded edges require source identifiers.

**Run all lenses** shares a full revision scan for Spectrum, Sentinel, Ensemble and Pulse when the source exceeds either window limit. Resolve, Nexus and Oracle use the bounded prefix. Verification reloads both inputs from the pinned revision. Each finding retains its own input method and examined and total counts alongside its calculation denominator, so a mixed stage does not imply every lens examined the whole file. Change Investigation remains a separate full-source product.

New stage receipts identify the input method and actual rows examined. A source window can contain the entire revision when the data fits within its limits. Check the examined count against the recorded total when available. The finding denominator describes the population used in a particular calculation and can be smaller. New findings have stable IDs assigned at computation and retained by continuations. Resolve an ID within an authorized run. Historical findings remain readable without these links.

Spectrum uses the first eight scanned records to choose up to six numeric measures. It keeps explicitly assigned group, order and target fields, and headers that indicate IDs or categories, outside the projection. The online covariance reducer includes every complete row in the scan. It reports a component when at least eight rows and three quarters of scanned records are complete and the first component explains at least 80% of standardized variance. The component reports those counts, field weights and examples from the original revision. Raw values and typed summaries remain visible.

Profile v2 evaluates order, grouping and measure roles together across up to 256 deterministically sampled records. The plan reports the directly evaluated population, usable rows, method and display limits. The date-based Pulse recipe uses Monday UTC weeks and arithmetic means when a measure is selected. It can scan the full source and display up to 12 series-week combinations. Complete, qualified measured series within the analysis window can also produce a forecast.

Verify checks candidate findings and cited row IDs against the pinned revision and recorded coverage. Its receipt records whether recomputation passed, failed, or could not start. A passed receipt includes the number of distinct source references retained as evidence. Findings distinguish observed values, estimates, inferred relationships, unsupported inputs and rejected results. Publish records a deterministic summary and commits the durable publication with Jobs completion under the current revision and delivery lease. The analysis pipeline is available with backend inference disabled. With inference enabled, **Ask Assistant** on a completed analysis job can explain bounded facts from that job's verified publication.

## CPU model qualification

Oracle can fit a small numeric regression network on an eligible CSV with an explicit numeric target and one to eight selected numeric features. It requires complete coverage within the analysis window and rejects repeated feature vectors and direct or affine target copies. It keeps deterministic training, validation, and test partitions, and learns scaling on the training partition. A model must beat both the training-mean and fitted linear baselines by at least five percent RMSE on validation and test. The finding records separate `oracle_evaluation.fit_id` and `oracle_evaluation.split_id` identities for the actual fit and fold membership, together with the producing model, held-out errors, and source evidence. Training runs inside the Oracle job without a GPU or a model download.

Oracle uses a held-out majority baseline for eligible categorical targets and records its fit and split identities with deterministic computation provenance. It preserves group and time boundaries when selected and uses completed session-level observations for BBK. Pulse evaluates temporal baselines against later observations when its ordered field and history qualify. Actor catalog rows provide static records.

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
python3 scripts/agent_cargo.py test --locked -p argos-api-host --features embedded \
  --test local_ipc_binary dataset_visual_products_publish_and_reopen_after_restart -- --exact
python3 scripts/fleetworks_verify.py native-ui --agent --list-scenes
```

For an installed-app walkthrough, open **Workstation → Choose folder** and use **Choose folder** in the launch view to register an empty directory. Select that folder and choose **Start Embedded**. Open **Workstation → Data → Import CSV**. Try a synthetic CSV with `event_time,region,carrier,shipment_id,delivery_minutes,final_status`, 12 dated weeks and four carriers. Put a measurable change in the last week's records beyond row 4,096. Check the tentative options in **Import CSV**, the profile's row counts, and the reasons for the recommended and available products. Build the trend brief and change investigation. Select the last week's point and inspect its highlighted evidence. Compare the grouped changes with the eligible totals from both weeks. Restart Embedded in the same folder and reopen both products from **Data**. Open **BBK** from the product rail to check standalone local play.

The Linux native CI lane runs the real private IPC parity harness and captures the production Rune views at 1280×800 and 640×480. Keep the source revision, workflow run and artifact together when reporting results.

The scoped Linux x86-64 Embedded PR check imports a synthetic 200 MiB CSV. It uses the same importer as the full benchmark, verifies the row count, and records bytes, rows, elapsed time and sampled peak resident memory in the Actions job summary. The initial size targets about five minutes for the import itself, not including builds or runner setup. Other platforms and full compatibility runs do not repeat the import.

Run [Embedded compatibility](../../../.github/workflows/embedded.yml) with `csv-import-profile=benchmark-1gib` for the exact 1 GiB import. This is a manual diagnostic, not part of routine checks. Use `smoke` to time just the 200 MiB profile on demand. Both options use one Linux x86-64 runner rather than the compatibility matrix.

```sh
gh workflow run embedded.yml --ref <branch> -f csv-import-profile=benchmark-1gib
```

For local diagnostics, set `FLEETWORKS_ANALYSIS_BENCH_BYTES` from 1 KiB to 1 GiB according to available storage:

```sh
FLEETWORKS_ANALYSIS_BENCH_BYTES=33554432 \
  python3 scripts/agent_cargo.py test --locked -p argos-osint-core --features embedded \
  --lib storage::analysis::tests::csv_import_resource_measurement \
  -- --exact --ignored --nocapture
```

The resource test reports the fixture SHA-256, elapsed import time, sampled peak RSS and concurrent dataset-list latency. The first list request is due at import start. Each later request is due 200 ms after the previous one completes. The nearest-rank p95 includes scheduling delay and the repository read. It excludes UI rendering. Very small fixtures can finish before the first probe and report `unavailable`.

For an ING-4 comparison, run the same instrumented test on pinned Nightly and the candidate with identical compiler settings, storage and hardware. Check the fixture hashes and row counts. Alternate the order across three 1 GiB pairs. Keep every log and require at least 20 probes per run to resolve the upper 5% tail. Compare median throughput, maximum sampled RSS and the worst per-run p95 for each build. The respective limits are at least 115%, at most 110% and at most 120% of Nightly. Smaller fixtures and unpaired CI timings are diagnostic only.

### Saved evidence open benchmark

The opt-in EVD-4 test publishes a Spectrum report for each of two synthetic 48,000-row CSVs. After a clean Embedded restart it opens 50 distinct saved references per dataset over registered IPC. The test checks exact row IDs and complete source values and reports 100 monotonic elapsed times and their nearest-rank p95 in nanoseconds. Import, publication, restart, and row validation sit outside the timed calls. The measurement covers the Embedded request and response path.

Run the same test source and module declaration against Nightly `1ad266162ed77597ac8ef3e1fa0a1ba170afb47c` and the candidate. Use the same idle host, storage, toolchain and build settings. Use each checkout's Cargo-built companion, or record the matching companion artifact if using the parity harness override. Set `FLEETWORKS_EVD4_REVISION` to the full measured commit and run:

```sh
python3 scripts/agent_cargo.py test --locked -p argos-api-host --features embedded \
  --test dataset_studio evidence_benchmark::saved_evidence_open_benchmark \
  -- --exact --ignored --nocapture
```

Save the populated JSON object printed after `EVD-4 ` from the successful Nightly run. Leave `FLEETWORKS_EVD4_BASELINE_JSON` unset during that run. Set it to the saved Nightly JSON path for the candidate. The candidate test requires the same ordered references and rejects a p95 greater than 110% of the Nightly p95.

## Offline datasets for training and evaluation

Use the [synthetic generator](../../../tools/dataset-scenarios/README.md) for reproducible
CSV cases with separate expected facts. Keep the [public evaluation snapshots](../../../tools/dataset-evaluation/README.md)
reserved for frozen candidates. The generator and grader run independently of Embedded.

The opt-in [Workstation discovery experiments](../../../tools/workstation-discovery/README.md)
replay the pinned complete and sampled scorers, test review suggestions separately
from primary decisions, and compare numeric projections and field shortlists.
They run offline with local inputs and leave Embedded and the released models unchanged.

### Reading a source and its findings

A completed profile introduces the source, individual fields and a question to investigate. Use the guide controls to revisit a field or advance without submitting a run. In Studio, eligible charts can switch between a saved comparison and the records behind it. The measurement and the size of the supporting group answer different questions. A missing or incompatible denominator removes that comparison.

Open a result for a visual brief. Read the finding alongside its verification state and coverage, then inspect the chart or table and the limitations below. The source references stay bound to the saved revision. In Assistant, expand an answered turn for a short walkthrough of its observations. Measurement bars use typed values from the reply. Moving through the explanation makes no new request.

For native visual review use the synthetic scenes `analysis-profile`, `analysis-product-change`, `analysis-studio-explore`, `studio-vigil-observation` and `inbox-qa-measurement`. These demonstrate presentation only.

### Adaptive review in Studio

A published exploration exposes Atlas for supported associations, Pulse for
ordered or grouped comparisons, Frontier for eligible follow-up lenses and
Synthesis for complementary findings. The same chart and record inspector
retain the evidence boundary. Selecting a tab never submits work. Frontier
ranks unused supported choices, then opens the existing lens review. The
operator can stop an automatic journey independently. The new optional
`ExplorationContext.admission` records revision, admitted lenses, profiled
rows and one lens per admission in the existing Job. Older records omit it.

Computer settings show local shadow availability. An explicit Frontier opt-in
scores bounded numeric profile grids only after matching verification and
publication. The profile-bin redundancy proxy differs from raw identifier
pairs in the lab. No neural result chooses a job or verifies a claim.
See [the lab protocol](../../../tools/adaptive/README.md) and
[Vigil](watch.md) for the separate temporal adapter.
