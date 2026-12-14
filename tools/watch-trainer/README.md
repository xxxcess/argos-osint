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

The first command exports four independent JSONL files. The second checks the corpus digests, source and time separation, gradient numerics and frozen holdout scores. The third refits both models and checks exact artifact reproduction in the authoring environment. Floating-point libraries can affect byte parity. Run the trainer without flags only to deliberately replace the [checkpoint](../../crates/argos-osint-core/src/watch/model/v1.json), development probes and [evaluation](evaluation.json). Treat subsequent work on these cases as development and reserve a new holdout before making further claims. A new binary must be built to deploy any changed weights.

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

[The Rust runtime](../../crates/argos-osint-core/src/watch/model.rs) encodes up to 32 preceding observations. It excludes later wall-clock evidence and uses up to eight rows per age range ending at 15 seconds, one minute, ten minutes and one hour. The shared 21-to-12 event encoder sums each set and normalizes by the square root of its size. The 12-unit GRU processes the four sets from oldest to newest, followed by the focus row, with no state carried between owners. The output has seven scores. This gives 1,255 learned parameters. Invalid weights or insufficient confidence select Wait.

## Results and limits

Of the 1,600 holdout decisions, 106 had only Wait available. On the remaining 1,494, the model matched the intended action 1,277 times (85.5%). An otherwise identical model retrained with just the focus event matched 902 times (60.4%). Selecting the first eligible action matched 515 times. Always waiting matched 605 times. The Vigil model selected an unnecessary check 6 times, waited when a check was expected 23 times, and chose a different eligible check 188 times. The eligibility mask excluded unsupported checks.

On the 800 new-family cases, Vigil matched 589 decisions versus 431 for the focus-only model. **All 89 rapid-retry cases and all 98 mixed-job host links were misranked.** These are priorities for the next dataset revision. Do not infer a missing relationship from an unselected action. Keep deterministic alerts and manual checks available. No real-world accuracy, latency, resource or safety claim follows from this synthetic exercise.
