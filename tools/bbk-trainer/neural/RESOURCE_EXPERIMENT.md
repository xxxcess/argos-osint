# Shared resource allocation experiment

Offline research only. This adds opt-in Python experiments to the BBK trainer. Nothing is registered with native products or the package builder. No network or device telemetry is needed. The base is PR 225 at 788d4aee1031c7fd31938aa904f6af87b948dfe3.

## Replay

Use Python 3.12, numpy 2.3.5, pandas 2.2.3, scipy 1.17.0, scikit-learn 1.8.0, torch 2.8.0+cpu, statsmodels 0.15.0 and vega_datasets 0.9.0. The two data packages ship CSVs locally. Run from tools/bbk-trainer/neural. Use a trusted packaged hybrid checkpoint. The comparison used workstation-models/models/bbk/fleetworks-moe.pt from GitHub Actions run 51996671111 artifact 17932001505 with SHA-256 cd0db67636d2ead0b251643c6c4a127b765a769d606f0b15f15ac4b7144ca01f. The source modules were pinned separately from this previously generated checkpoint.

```bash
export OMP_NUM_THREADS=1 OPENBLAS_NUM_THREADS=1 MKL_NUM_THREADS=1
python -m unittest -v test_resource_policy
for rep in 0 1 2 3 4 5 6 7; do
  python resource_labs.py --base "$CHECKPOINT" --rep "$rep" --out results
done
python resource_tables.py --model results/allocator0.json --out results/tables.csv
python resource_cost.py --model results/allocator0.json --out results/cost.csv
python resource_drift.py --out results/drift.csv
python resource_report.py results
```

## What the experiment measures

- The scheduler prioritizes a pool of 60 local cases. It evaluates public features with a logistic model and calls the destination neural ranker only for the chosen case. All arms spend the same number of probes and waits. Unselected clocks pause. Unlike a continuously arriving stream, this tests ordering given a finite action budget. The fixed-work gate does not learn when to stop. The experiment records operation counts, not hardware latency. Full-budget hits must match within a seed.
- All allocator fits use training cases. Shared training uses 768 episodes across two domains. The transfer control uses only the opposite domain (384). Linear and shared use the same pool. Shared and transfer include quadratic interactions and double the weight of training cases for drift, sparse evidence, partial attribution and missingness. No family identity is used at inference. The target-domain ranker uses its own 96 training episodes per replicate. Eight replications vary the rank fit and test sets, not the shared allocator fit. Shift changes cue quality and arrival delays. The area statistic integrates reachable-target recall from zero to full work, with paired descriptive t intervals against round robin. Multiple comparisons are exploratory. The starter ranker and training distribution differ from the previous offline study. Use within-run contrasts.
- The 184-byte little-endian summary tracks finite values, missing count, running mean and second moment, fast and slow means, total positive events and a rolling 16-ID buffer. The caller defines a hit. Nonfinite values are excluded from moments. Check n before reading an empty mean. This is a serialized payload per statistic, not a RAM budget. Tables retain working masks during selection, and inference requires model weights, features and case state. A receipt ID alone cannot reconstruct a discarded source.
- Table sampling uses 24 new paired orders after an initial 12-order pilot. Repeated orders measure sensitivity to sampling on these tables, not generalization across independent populations. CO2 and fertility are random-access missing-cell tasks with no side columns. Fertility is flattened by country over 1960–2011. The Seattle task seeks days with at least 25 mm of precipitation. Screening charges three ancillary weather values per row for this task. The cost control replaces them with constants. Count these reads separately before selecting a policy.
- Shared scoring uses a hand-designed mapping and frozen BBK coefficients. Cheap uses neighborhood or weather cues directly. Both reserve about 35% of batch draws for random exploration, with a ratio estimate of the unseen complement. Protected uses cheap scores plus a disjoint random tenth reserved for estimating means. It builds this reserve with 40% of each cumulative budget until 25% coverage, then holds that estimate fixed until census. Remaining focused work includes an exploration floor after the reserve fills. This is a follow-up on the same sources. Stratification and uniform sampling are controls. Mean tolerance is 0.1 population standard deviations. Discovery and estimation are separate endpoints.
- Drift uses four ordered historical series, a fully read reference prefix and 32 systematic offsets in later blocks. Labels are offline sustained level departures, not known incident records. Each block is scored after it ends. Compare last reading with a running mean on identical sampled timestamps. No learned allocator participates in this component test. The offsets reuse the same histories. See resource_drift.py for phase correction, discarded tails and definitions.

The workload does not establish live monitoring, native Workstation accuracy, or operational security outcomes. Keep model promotion separate from experimental results.

## Separate persistence follow-up

The original shared model traded away some drift cases. Test a scheduling-only adjustment on different Infil populations. See resource_persistence.py. For each replicate, run the following after creating the results directory.

```bash
python resource_persistence.py --base "$CHECKPOINT" --rep "$rep" --out results
```

The original run reused local Infil rank weights with the same training seeds, data, frozen backbone, fit and scorer code. Without --rank the script regenerates them. The check panel is an exact repeat, excluded from discovery claims. Run python resource_verify.py results after all eight repetitions. The independent panels start at seed 932200 and include the same fresh and noisy conditions. The priority bonus uses only public support, persistence, deviation, quality and amplitude. This diagnostic is deliberately separate from the standard arm and cannot create evidence or trigger deployment.
