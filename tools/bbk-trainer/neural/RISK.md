# Shared risk-sensitive exploration

## Scope and qualification

Experiment on experiment/shared-resource-policy-1226, stacked on PR #225. Fit one pooled allocator and two directional controls. Verify floor and budget invariants, compare held-out simulation receipts and replay historical sources. Keep data collection changes offline. A separate native PR displays actual work and an advisory allocation. This experiment alone does not change Studio or Vigil collection.

The same weighted logistic model (eight public cues and interactions) estimates hit likelihood on 96 training scenarios per family, seed 1124000. The earlier allocator doubles weights for sparse, missingness, drift and partial attribution cases. Only initial visible training candidates contribute. Training labels and family names are absent at decision time. Priority blends 65% learned score, 15% uncertainty (four times p times one minus p) and 20% maximum of unsupported novelty, persistent deviation and incompleteness. These are design choices. An increased priority does not assert a higher calibrated event probability.

## Coverage

For a batch of n actions protect at least ceil(n/10) and permit up to ceil(3n/10). Interpolate the difference by pressure with nearest-even rounding. In BBK, dedicate the initial floor to distinct unvisited cases with legal probes, ordered by risk. Reject an infeasible floor before advancing the pool. After that consider additional high-risk cases every third action within the risk allowance. The ordinary statistical selector, WAIT gate and evidence reopen quote remain common. This tests transfer of the reserve alone. The ordinary scorer already knows both domains. No neural calls occur. Use open_stat to study the effect of the reserve without changing reopen pricing.

For tables protect low-support portions of the focused batch alongside existing representative and random samples. Streams use a different hard constraint of one anchor in every complete window, including future windows. See RISK_REAL.md. These guarantees cover exploration actions. They cannot guarantee discovery of an arbitrary rare event.

## Results

Eight paired repeats per destination and panel using the same archived held-out cases. Every historical statistical, priced-reopening, fixed reserve and dynamic control matched its saved answer hash. All 96 new allocation runs honored their bounds. Results below pool ordinary and shifted cases. CPU totals are measured over 32 pools per arm.

| Reserve training | Kingdoms recall | Infil recall | CPU seconds | Input bytes |
|---|---:|---:|---:|---:|
| Statistical baseline | 82.97% | 83.88% | 2.29 | 4,236,991 |
| Prior domain dynamic | 83.11% | 84.76% | 2.92 | 4,121,500 |
| Kingdoms | 82.93% | 83.66% | 4.09 | 4,128,954 |
| Infil | 82.97% | 84.36% | 4.43 | 4,126,447 |
| Shared | 82.97% | 83.88% | 3.87 | 4,127,695 |

Shared reserved 1,625 of 7,188 actions with 733 mandatory probes. Every arm stored 382,032 logical bytes. Shared found 228 of 252 sparse targets, 385 of 448 delayed targets, 382 of 470 drift targets and 393 of 489 missingness targets. Dynamic found 228, 386, 396 and 396 respectively. The switch from stat to open_stat alone reduced input to 4,130,269 bytes with the same total hits. Most of the byte reduction was due to reopening decisions.

Training three models took 1.21 CPU seconds and their serialized files total 3,364 bytes. Runtime CPU covers collection, decision overhead, probe verification, encoding and a verified synced checkpoint write chosen by median CPU of three trials. Exclude setup, training, truth joins and readback. Host load affects timing. No filesystem, energy or monetary savings are extrapolated. Repeated panels are exploratory, with no new independent qualification.

## Replay

Use the dependencies in RESOURCE_EXPERIMENT.md. The evidence archive includes allocator.json and the prior dynamic control files. Rebuild them with DYNAMIC.md if absent. Run in tools/bbk-trainer/neural.

```bash
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1
python -m unittest -v test_risk test_dynamic test_learn test_acq test_price_policy test_resource_policy
python risk_bbk.py --out risk --prior dynamic --model allocator.json
python risk_real.py --out risk
```
