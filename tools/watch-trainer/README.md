<a id="watch-action-selection"></a>

# Vigil action selection

Vigil chooses a read-only local check, or waits. This experiment measures which check the model selects. It does not measure malware detection, confidence that an app sent specific bytes, or whether outbound access should be granted. Rules, tool eligibility and permission checks run separately.

## Reproduce

The offline authoring environment used Python 3.12.16 and NumPy 2.3.5 with single-threaded BLAS. No device, packet capture, account, remote provider or installed model is required. From the repository root run the following commands.

```sh
python -B tools/watch-trainer/train.py --data-only --export .agent-scratch/watch-data
python -B tools/watch-trainer/test_watch.py -v
python -B tools/watch-trainer/train.py --check
```

The first command exports four independent JSONL files. The second checks the corpus digests, source and time separation, gradient numerics and frozen holdout scores. The third refits both models and checks exact artifact reproduction in the authoring environment. Floating-point libraries can affect byte parity. Run the trainer without flags only to deliberately replace the [checkpoint](../../crates/fleetworks-vigil-runtime/src/watch/model/v1.json), development probes and [evaluation](evaluation.json). Treat subsequent work on these cases as development and reserve a new holdout before making further claims. A new binary must be built to deploy any changed weights.

### Compiled v1 replay

```sh
mkdir -p .agent-scratch
python -B tools/watch-trainer/train.py --native-replay .agent-scratch/vigil-native-v1.jsonl
FLEETWORKS_VIGIL_REPLAY="$PWD/.agent-scratch/vigil-native-v1.jsonl" \
  python3 scripts/agent_cargo.py test --locked -p fleetworks-vigil-runtime --features embedded \
  watch::model::tests::native_replay_parity -- --ignored --exact --nocapture
```

The isolated test uses an export of all 1,600 legacy holdout cases and additional chronology, retention and eligibility boundaries. It compares the compiled scorer with Python for eligible masks, selected actions and logits. The test prints cold policy initialization and warm multi-choice wall-clock percentiles for feature extraction, ranking and receipts on the selected machine and build profile. The timings exclude deterministic checks, storage and collection. Record the hardware and workload for any comparison.

### Packaged MOD-2 replay

Use the source checkout for the candidate revision. Verify and extract the native archive with `scripts/fleetworks_candidate.py verify-native --directory`, keeping the release receipt with its manifest SHA-256. On the target machine, run the following command against the extracted bundle.

```sh
python -B tools/watch-trainer/qualify_native_replay.py \
  --bundle "$bundle" --target "$target" --manifest-sha256 "$manifest_sha256"
```

The command regenerates the synthetic Python reference and checks that the package inventory, model resource, and bundled scorer agree on the checkpoint SHA-256. It invokes the packaged companion's offline `--role vigil-model-replay` and requires exact action masks and selected actions on 1,619 cases. Each of the seven logits must differ from the reference by less than 0.0001. The replay also checks checkpoint routing and distinguishes the single-choice Wait path from model inference. Save the JSON receipt with the package manifest and candidate revision for each of Linux x86_64, Intel Mac, and Apple Silicon.

The companion reads synthetic JSONL from standard input and exits without starting a service, storage, or collection. The Rust unit test `rejects_incompatible_vigil_checkpoints` checks that the loader rejects corrupt schema, feature and action metadata, invalid thresholds and weights, and missing weights.

## Data contract

One JSON line represents one independent decision. Its metadata contains a split, synthetic source, scenario family and desired action. Only the ordered `observations` array enters the feature encoder. Rows follow [Observation](../../crates/fleetworks-contracts/src/watch.rs) with arrival IDs, millisecond timestamps, optional fields and zero defaults. The last row is the event being investigated. No system identifiers or traffic were collected for training.

| Observation | Examples | Desired local question |
| --- | --- | --- |
| File | Scoped relative path, size, SHA-256, optional first host, pending hash | Is this digest reused or path revised? Is a host shared with a request? |
| Registered request | Tool ID, host, app, attempt count | Is there a recent file reference or an earlier attempt? |
| Interface | Interface and subnet context tag, bytes sent and received, packet count and elapsed milliseconds | Is comparing this rate with recent rates useful? |
| Socket | Remote endpoint, IP, count, optional app identity | Is this a newly observed address, a changed application, or ordinary activity? |
| Gap, removal, saved lookup | Lost coverage, deleted file, already reviewed digest | Wait until additional evidence arrives. |

Synthetic labels specify the preferred next investigation step. A request near a file reference can justify comparing evidence without inferring causation. A rapid rate increase can justify checking a baseline while that baseline is still learning. The labels never assert infection. A historical join may concern an older revision. Record IDs, raw filenames, addresses, hashes, application names, alerts, analyst decisions, free text and scenario labels never enter the neural layers. The encoder uses presence, equality, event type, log-scaled byte rates, duration, age and a focus marker.

## Partitions and model

| Partition | Decisions | Observations | Use |
| --- | ---: | ---: | --- |
| Train | 9,600 | 77,902 | Fit both models, including mixed file and request activity, periodic backups and competing interfaces |
| Calibration | 1,600 | 13,679 | Choose the minimum top eligible probability for action on a fixed grid |
| Development | 1,920 | 16,734 | Diagnose failures and export cross-language probes |
| Holdout | 1,600 | 21,065 | Frozen evaluation with unseen stations, later dates, IPv6 and denser unrelated traffic |

Workstation keys and time windows are disjoint. Each row uses a reserved host or documentation IP when a destination is present. Workload labels and filenames may repeat across episodes. The holdout contains 800 decisions in eight scenario families absent from the earlier partitions. The remaining 800 test familiar scenarios on shifted sources. Episodes are synthetic and independently generated. They do not model the true frequency of incidents on customer devices.

[The Rust runtime](../../crates/fleetworks-vigil-runtime/src/watch/model.rs) encodes up to 32 preceding observations. It excludes later wall-clock evidence and uses up to eight rows per age range ending at 15 seconds, one minute, ten minutes and one hour. The shared 21-to-12 event encoder sums each set and normalizes by the square root of its size. The 12-unit GRU processes the four sets from oldest to newest, followed by the focus row, with no state carried between owners. The output has seven scores. This gives 1,255 learned parameters. Invalid weights or insufficient confidence select Wait.

## Results and limits

Of the 1,600 holdout decisions, 106 had only Wait available. On the remaining 1,494, the model matched the intended action 1,277 times (85.5%). An otherwise identical model retrained with just the focus event matched 902 times (60.4%). Selecting the first eligible action matched 515 times. Always waiting matched 605 times. The Vigil model selected an unnecessary check 6 times, waited when a check was expected 23 times, and chose a different eligible check 188 times. The eligibility mask excluded unsupported checks.

On the 800 new-family cases, Vigil matched 589 decisions versus 431 for the focus-only model. **All 89 rapid-retry cases and all 98 mixed-job host links were misranked.** These are priorities for the next dataset revision. Do not infer a missing relationship from an unselected action. Keep deterministic alerts and manual checks available. No real-world accuracy, latency, resource or safety claim follows from this synthetic exercise.

## Matched development study

```sh
python -B tools/watch-trainer/test_development.py -v
python -B tools/watch-trainer/development.py --output .agent-scratch/vigil-e2.json
```

The study fits the original-feature comparison first. Each arm uses 9,600 training episodes, 1,600 calibration episodes, five matching fitting seeds, 20 epochs and the same eligibility masks. The crossed distribution changes histories for retries, matching-file requests and destination controls while preserving each focus kind, mask and preferred action. It varies burst sizes and timing, competing hosts and file age. `--data-only` stops after this first comparison. `--generator-seed` changes crossing independently of the fitting seeds.

The factorial comparison adds factual summaries only at the focus frame, gathering counts and timing from the same retained rows as the original model. A parameter-matched control adds generic history counts and ages without host/tool relations. Each arm uses its own calibration partition and reports decision counts, wrong actions, waits, ranks and margins on the same open evaluation rows. `holdout` in this report names the historically committed partition. These data and scores are development evidence. The report records the v1 digest alongside the results.

On the open v1 regression cases, generator seed `20261214` produced the following correct-action ranges across the five fitting seeds.

| Training history and features | Rapid retries / 89 | Competing-host links / 98 |
| --- | ---: | ---: |
| Original history, original features | 0–89 | 0–50 |
| Crossed history, original features | 89 | 80–97 |
| Original history, typed features | 89 | 1–94 |
| Crossed history, typed features | 89 | 98 |
| Original history, generic summaries | 0–89 | 0–19 |
| Crossed history, generic summaries | 89 | 91–98 |

The crossed data stabilized the retry decision and improved host-link recovery with the original feature schema. A data-only replication using generator seed `20261215` also recovered all 89 retry cases in every fit and scored 54–98 of 98 competing-host links. The combined arm recovered all 187 targeted cases in every fit. It missed 37–152 of 889 expected actions and selected 8–38 unnecessary checks among 605 preferred Wait cases. Every combined fit exceeded at least one of the proposed missed-action and unnecessary-check ceilings on these open cases. Keep the bundled v1 checkpoint while qualifying a successor on independently authored cases.

```sh
python -B tools/watch-trainer/development.py --pooling-ablation --output .agent-scratch/vigil-e3-pooling.json
```

The pooling comparison fixes the crossed distribution, retained history, typed summaries, fitting seeds and 12-unit GRU width. Both arms add one log-count channel per frame and use 1,387 scalars. The comparison varies only square-root versus mean normalization. The E2 combined arm supplies the square-root reference without the extra count channel.

Both pooling arms recovered all 187 targeted cases in all five fits. Square-root plus count missed 12–95 of 889 expected actions and selected 4–26 unnecessary checks among 605 preferred Wait cases. Mean plus count missed 13–88 and selected 7–59 unnecessary checks. One fit per arm met both proposed error-rate ceilings by point estimate on the open cases. That seed sensitivity leaves the pooling choice unresolved. Relation-specific pooling, an ordered tail, and a separate retention study remain development experiments.

## Independent panel scoring

Prepare the panel in a separate evaluator workspace from independently specified workloads and actual offline collector or replay paths. Freeze labels, templates, splits, eligibility and deterministic result oracles before opening the cases. Freeze the candidate and then collect its native predictions. Run the scorer only when those conditions are met.

```sh
python -B tools/watch-trainer/holdout_v2.py /path/to/sealed-vigil-run
```

Provide `manifest.json` with schema `watch-independent-v2`, `candidate_frozen_before_open`, and SHA-256 receipts for `cases`, `runtime`, `checkpoint`, `predictions`, `label_policy`, `evaluator`, and `capability_profiles` under keys ending in `_sha256`. Retain source, recipe, template, capability and freeze provenance with the run. The evaluator checks the exact case, prediction and evaluator bytes. Establish native runtime and custody provenance from the accompanying artifacts.

Provide `cases.jsonl` with one row per case. Rows carry `case_id`, `session_id`, `template_id`, `panel` (`primary` or `contract`), `stratum` for primary cases, the focus observation, `eligible` actions in `scenarios.ACTIONS` order, the uniquely `preferred` action or null, and the predeclared `acceptable` action set. `evidence_arrivals` records IDs, timestamps and session IDs; `result_oracles` supplies `related` IDs in expected output order and `result_contains` literals for every eligible non-Wait action. Keep case labels and oracles separate from the runtime replay input. Native `predictions.jsonl` rows carry `case_id`, `eligible`, `selected`, `related`, and `result`.

The scorer checks 3,200 multi-choice primary cases and 256 Wait-only contract cases. It reports template/episode-clustered intervals, positive target denominators, ambiguity, false and missed actions, and causal or deterministic result discrepancies. Panel passage is one qualification input. Legacy paired regression, session replay utility and redundancy, native resource measurements, and packaging evidence remain separate gates.

For the VIG-2 readiness gate, run `python -B tools/watch-trainer/readiness_vigil.py /path/to/sealed-vigil-run` in the evaluator workspace. It invokes the same frozen grader and additionally requires at least 95% macro preference accuracy, verified Wait results, and 256 correct singleton controls. A recorded Wait decision must carry the native result `No additional local check selected. Resume on new evidence.` and `related: []`. Native gap, removal, and saved lookup observations have no decision. For these controls, export `selected: "wait"`, `related: []`, and `result: null` or an empty string. The readiness report contains aggregate metrics and digests only. Keep the sealed cases and individual outcomes with the evaluator.

## Open development challenge

Run from the repository root with the trainer's NumPy environment.

```sh
python3 -B tools/watch-trainer/challenge.py
python3 -B tools/watch-trainer/challenge.py --compare
python3 -B -m unittest discover -s tools/watch-trainer
```

The standalone challenge generator builds 400 synthetic decisions in each of
eight strata without calling the training episode generator. It mixes file and
socket background activity with irregular requests, competing hosts, history
pressure, delayed arrivals, gaps, and changes to interfaces and applications.
It reads no workstation observations. The default command scores the bundled
checkpoint. The comparison additionally fits five in-memory crossed relational
models using only the existing training and calibration partitions. The fits
use the same event bounds, eligibility masks and action budget as the baseline.
The challenge never changes a checkpoint, policy threshold or runtime setting.

Only uniquely preferred decisions enter the mean of the eight stratum rates.
When two checks are supported by simultaneous cues, either is acceptable and the
300 dual-cue decisions are scored separately. The 256 Wait-only contract cases
also stay outside the primary score. For hard positives, an omitted match means
the bounded encoder lost the evidence even though the full causal input
contained it. A request for a new host with no matching history prefers
destination review. The synthetic labels describe utility, never a threat verdict.

The report identifies the checkpoint and generated panel by SHA-256 and contains
only aggregate measurements. These are open, repeated workload patterns. Do not
use them as independent templates or feed this output to the sealed evaluator.
Native tool results, sustained-session utility and native CPU latency remain
separate evidence requirements.

### Development observations on the R3 checkpoint

Seed 20261215, NumPy 2.3.5, generated panel SHA-256
`58446344254beb9e59729c09937309704cb9464d2ca754730e1b6624978beb0f`.
The comparison uses 20 epochs per seed and 1,351 parameters against 1,255 in v1.

| Arm | Macro preferred | ReviewJob / 300 | LinkHost / 300 | Missed / 1,800 | Unnecessary / 1,100 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Bundled v1 | 81.47% | 166 | 132 | 122 | 5 |
| Crossed relational 913577 | 92.94% | 300 | 291 | 92 | 0 |
| Crossed relational 913578 | 93.25% | 300 | 291 | 82 | 0 |
| Crossed relational 913579 | 94.09% | 300 | 291 | 55 | 0 |
| Crossed relational 913580 | 92.94% | 300 | 291 | 31 | 0 |
| Crossed relational 913581 | 94.66% | 300 | 291 | 37 | 0 |

All arms selected zero unsupported actions and passed 256/256 singleton checks.
Keep v1 active. One fit missed more than 5% of required actions. The encoder
omitted the matching file for nine competing-host positives. Under the separate
retention and chronology stress, the same bounds omitted 125 of 200 positive
links. Each refit scored 275/400 in that stratum. Test a bounded causal summary
against an equal-cost control before considering a runtime change.

### Matched history replay

`python3 tools/watch-trainer/history_comparison.py` compares cue retention on
the 400 open chronology cases. It runs the current arrival-and-age window and
gives the bounded summary and a larger arrival-order buffer the same 64 KiB
ceiling. The receipt reports peak retained Python object bytes for each arm.
Packaged runtime memory and policy selection require separate measurements.

`test_history_comparison.py` exercises the owner and collection epoch boundary,
arrival and timestamp cutoffs, known job attribution, missing coverage, and
eviction under the shared budget. The replay measures visibility of prior
observations. The bundled policy and deterministic warnings are unchanged.

### Public retention comparison

Run `python3 -B tools/watch-trainer/history_comparison.py --five-seeds` to compare
the current 32-arrival window, a byte-limited FIFO and the scoped summary under
the same 64 KiB retained-object ceiling. The first seed is the original public
panel. Each seed contributes 200 positive links, 100 expired examples and 100
future examples. Report the actual peak bytes per arm. These are Python object
sizes and do not measure native process RSS or policy accuracy.

To check native visibility at the original cutoff, export just the public
observations. The Rust test pins their SHA-256 and checks the trained window,
the advisory summary and both negative controls. It leaves the shipped GRU
and its action mask unchanged.

```sh
python3 -B tools/watch-trainer/export_retention.py > chronology.jsonl
FLEETWORKS_VIGIL_CHRONOLOGY="$PWD/chronology.jsonl" python3 scripts/agent_cargo.py test --locked -p argos-osint-core --no-default-features --features embedded --lib replay_public_retention_chronology -- --ignored --nocapture
```

Use the separate `storage_bootstrap` tests with required Embedded storage to
verify restart, owner isolation and saved decisions. Keep public stress results
separate from the independent Vigil assessment.


### Matched WAIT/rank challenger and retained-object saturation

Run the development experiment without changing the installed v1 checkpoint:

```sh
python3 -B tools/watch-trainer/qualification_experiment.py --out /tmp/vigil-open-gate.json
python3 -B tools/watch-trainer/history_comparison.py --dense
```

The experiment fits the same multiclass ranking network per seed, for all 15
fitting seeds 913577–913591 with the predeclared 20-epoch budget. An independent
binary WAIT model receives the same training examples and 20 epochs; this adds
a complete fit per seed and must be counted as extra work. Its probability,
the rank network's non-WAIT probability, and their equal-weight average compete
as gating arms on calibration only. Rank among non-WAIT actions uses the same
multiclass checkpoint and the eligibility mask in all arms. Calibration uses
crossed and uncrossed legacy calibration episodes and separately generated
stress and authored calibration panels. No open test labels choose the gate or
cutoffs. The report includes all arm results, selected gate, calibration
denominators, exact split hashes, missed and unnecessary counts, eligible
singleton and ambiguity results, and worst-panel seed passage (<5% missed,
<2% unnecessary, zero unsupported). The legacy holdout and repeatedly reviewed
stress/shift seeds are public diagnostic regressions, not blind qualification.
The additional stress (20261221) and authored shift (701939) instances are new
to this selection procedure, not independently sealed customer scenarios.

The saturation command measures the retained Python object graph after every
admission for 48 keys × 16 points, at multiple string widths. Compact integer
arrays and oldest-key eviction enforce 65,536 bytes; under byte pressure the
research summary can evict earlier than the native implementation. The
measurement excludes transient allocations, interpreter overhead outside retained
history and native RSS. Neither the open simulation screens nor the Python
memory test establishes native latency, parity, installed model identity, real
device performance, or release qualification. All remain separate requirements.
