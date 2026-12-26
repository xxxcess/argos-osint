# Product readiness and evaluation

[Product identity](product-identity.md) · [Workspace design](../../design/product-workspace.md) · [Versioning](../code/versioning.md)

The roadmap follows two journeys. A user imports a dataset, inspects a verified finding and reopens the same publication after restart. A user opts in to Vigil, reviews a finding against permitted evidence and later returns to its history. Measure installed workflows separately from model exercises and source or package availability.

## Measured foundations

| Area | Current evidence | Qualification goal |
| --- | --- | --- |
| Synthetic datasets | 100,000 deterministic scenario IDs share 20 analytical families across all splits. [Scenario generator](../../../tools/dataset-scenarios/README.md) | Hold out mechanisms, combinations, source types and realistic histories. |
| Learned dataset selection | Reviewed v2 selected 90 change and 957 link reviews, and deferred 8,953 times across 10,000 synthetic cases. 1,055 cases had a supported proposal. Both policies deferred on seven eligible real tables before rules. v2 deferred on a delivery fixture where v1 produced a verified change, so v1 remains the bundled default in the reviewed source. [Sampled policy report](../../../tools/dataset-scenarios/sampled-policy.md#reviewed-candidate) | Measure field recognition, candidate generation, selection, computation and verification separately. |
| Real-data reference | Eight tables, 4,668 rows and 17 factual questions. The reference scorer checks expected answers on reserved inputs. [Frozen evaluation set](../../../tools/dataset-evaluation/README.md) | Record unfamiliar end-to-end questions and supported abstention cases across import, answer, publication and reopen. |
| Coverage and scale | Some reducers scan the full source in pages. Other algorithms use a 4,096-row or 16 MiB window, and plan selection can use a separate sample. [Dataset contracts](../code/dataset-analysis.md) | Preserve actual counts and limits by method. Target the expensive operations indicated by measurements. |
| Model lifecycle | Sampled policies have install, status, qualification, rollback and fallback controls. Different families have separate activation contracts. [Model lifecycle](../../../tools/dataset-scenarios/sampled-policy.md) | Report staged, qualified, active and fallback states distinctly for the selected family. |
| Vigil | The frozen synthetic task measures preferred next-check selection. Rapid retries and overlapping jobs remain weak cases. [Vigil scope and evidence](product-identity.md#vigil) | Measure useful and unnecessary reviews, missed observations, gaps and resource impact on approved workloads. |

The intelligence integration adds an Embedded dataset roadmap and a bounded statistical Vigil review path. Qualify each against its own incumbent and source scope. A synthetic recommendation, behavior or association metric applies to its named experiment. Track physical Linux and Mac sampling, platform access, false alerts per monitored device-hour, per-profile candidate false links, and end-to-end latency separately. Use independent held-out cohorts before any model activation. [Dataset roadmap](../code/dataset-analysis.md) · [Vigil receipt scope](../code/watch.md#statistical-behavior-and-evidence-correlation)
| Distribution | The release inventory identifies platform archives and source revisions. Rune fixtures supply production-view evidence for synthetic states. [Release artifacts](../code/versioning.md#release-automation) · [Installed verification](../code/native-verification.md) | Exercise supported OS dialogs, credential stores, updates and recovery with matching installed builds. |

## Proposed stages

1. **Dependable release.** Install verified packages without development tools. Complete the core data journey from a disposable workstation. Verify safe recovery from interrupted imports and publication, denied access, missing assets, and low storage. Exercise backup and restore for the state that the workstation owns.
2. **Useful beta.** Have participants complete both journeys without coaching on unfamiliar data and ordinary permitted device activities. Record recovery attempts, source coverage, accessibility, and idle, active and concurrent resource use.
3. **Demonstrated advantage.** Compare adaptive exploration with deterministic and simpler policies at equal action and compute budgets. Publish repeatable improvements and measured regressions on named workloads before promoting models.

## Evaluation record

Record the source revision, binary and model receipts, architecture, operating system, independent workload, methods, coverage, output, failures and cancellation. Measure completion, time to a first useful result, verified and missed findings, unsupported conclusions, appropriate abstention, redundancy, p50/p95 latency, CPU, peak memory, storage and battery where available. Set numeric goals after establishing a named baseline.

Reserve independent sources, task families, device histories and time windows from training, calibration, example design and checkpoint selection. Include ambiguous fields, mixed units and time zones, rare or benign changes, weak attribution, missing evidence and unsupported questions. For Vigil, cover software updates, brief and overlapping network events, cold baselines, permission revocation, sleep, stop and restart using consented or synthetic observations.

An installed record includes the package hash, actual operating system and architecture, target display and input methods, and evidence for successful or blocked cases. Use redacted diagnostics and disposable profiles for low storage, interrupted work, upgrade and restore checks. Preserve the workstation's credential and authorization boundaries when moving findings. [Native verification](../code/native-verification.md)
