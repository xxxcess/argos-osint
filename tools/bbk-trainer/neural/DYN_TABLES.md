# Dynamic table exploration

Run `OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 python dyn_tables.py` in this directory. See `dynamic/table.csv` for paired trials, `table-decisions.csv` for allocations, `table-summary.csv` for means and `table-fit.csv` for offline costs.

Each fold holds out one entire source. On each of the other two archives, 12 randomized trajectories provide 13 batches each. At a given state the training evaluator scores 0%, 10%, 20%, 40% and 60% allocations of the focused batch to blocks with few prior visits. The remaining slots take the highest statistical scores. The evaluator reads the union of those choices once per batch and measures change in hits per focused slot relative to zero reserve. A random action advances the trajectory independently of these labels. A standardized ridge regression predicts these five gains using progress, fraction of candidates needed, observed and representative hit rates, score spread, block support and neighborhood evidence. The largest prediction wins. This learns immediate discovery yield. It does not optimize future coverage.

The 12 evaluation placements per source repeat the prior seeds. All sampled policies retain the same representative panel, random exploration schedule and 75% target cap. Stat has no low-support reserve. Reserve uses fixed 20%. Priced adds the existing learned neural CPU gate to fixed reserve. Dynamic uses the new policy. Dynamic priced applies the same gate after the dynamic choice. The gate is trained on fixed reserve paths and may generalize poorly to new states. Seattle fixed75 also reads three full proxy columns. Other sampled policies use no proxies. Direct is a census. Seattle hits are days with precipitation of at least 25 mm. CO₂ and fertility hits are missing cells. Missing-rate estimates use the representative sample, since targeted discovery oversamples missing cells.

Online cost includes selection and terminal persistence with flush and fsync, using the middle CPU trial of three writes and its paired wall time. The reader starts on preloaded eight-byte cells. Loading, truth joins and disk readback verification are excluded. Answer bytes exclude resident models, temporary masks and candidate arrays. Receipts retain only 16 recent positive IDs per summary. Offline training reads and CPU are separate for ranker plus gate and for the new policy, including counterfactual reads. These are repeated permutations of three archives. Small paired changes do not establish transfer to unseen populations.

Checks include baseline parity against archived outputs when present, forcing the dynamic path to 20% and matching the old path byte for byte with and without the pricing gate, folded prediction parity, disjoint fitting sources, exact read caps and byte charges, unique acquisitions, restored totals and invariant representative missingness estimates.

## Results

|Table|Arm|Recall %|Reads|CPU ms|Wall ms|Answer B|Reserved reads|MLP calls|Missing rate MAE (pp)|
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
|fertility|direct|100.000|11388|77.32|86.30|184|0.0|0.00|0.000|
|fertility|dynamic|99.962|8541|141.12|152.09|368|1908.3|0.00|0.617|
|fertility|dynamic_priced|99.962|8541|158.44|170.24|368|1908.3|0.00|0.617|
|fertility|priced|99.955|8541|117.39|127.25|368|1238.0|0.00|0.617|
|fertility|reserve|99.955|8541|166.59|176.30|368|1238.0|0.00|0.617|
|fertility|stat|99.940|8541|138.88|147.01|368|0.0|0.00|0.617|
|seattle_blind|direct|100.000|1461|9.94|12.54|184|0.0|0.00|0.000|
|seattle_blind|dynamic|75.735|1096|20.59|23.97|368|169.8|0.00|0.000|
|seattle_blind|dynamic_priced|75.735|1096|18.78|23.27|368|169.8|0.00|0.000|
|seattle_blind|fixed75|98.039|5479|22.46|36.56|368|0.0|0.00|0.000|
|seattle_blind|priced|77.451|1096|20.95|25.08|368|159.0|0.00|0.000|
|seattle_blind|reserve|77.451|1096|12.11|15.54|368|159.0|0.00|0.000|
|seattle_blind|stat|76.471|1096|13.11|16.76|368|0.0|0.00|0.000|
|weekly_co2|direct|100.000|2284|15.78|17.85|184|0.0|0.00|0.000|
|weekly_co2|dynamic|98.164|1713|28.91|34.62|368|437.9|0.00|0.898|
|weekly_co2|dynamic_priced|98.164|1713|33.36|36.22|368|402.7|1.17|0.898|
|weekly_co2|priced|98.305|1713|28.09|32.62|368|249.0|1.25|0.898|
|weekly_co2|reserve|98.446|1713|31.73|35.90|368|249.0|0.00|0.898|
|weekly_co2|stat|98.305|1713|23.25|27.62|368|0.0|0.00|0.898|

- weekly_co2, dynamic vs reserve had -2 hits summed across placements (1 win, 8 ties, 3 losses). Action counts in ascending fraction order were 92, 4, 6, 7, 47.
- weekly_co2, dynamic_priced vs priced had -1 hit summed across placements (2 wins, 7 ties, 3 losses). Action counts in ascending fraction order were 89, 7, 6, 9, 45.
- fertility, dynamic vs reserve had +1 hit summed across placements (1 win, 11 ties, 0 losses). Action counts in ascending fraction order were 107, 2, 19, 0, 28.
- fertility, dynamic_priced vs priced had +1 hit summed across placements (1 win, 11 ties, 0 losses). Action counts in ascending fraction order were 107, 2, 19, 0, 28.
- seattle_blind, dynamic vs reserve had -7 hits summed across placements (2 wins, 5 ties, 5 losses). Action counts in ascending fraction order were 106, 1, 0, 0, 49.
- seattle_blind, dynamic_priced vs priced had -7 hits summed across placements (2 wins, 5 ties, 5 losses). Action counts in ascending fraction order were 106, 1, 0, 0, 49.

The learned policy selected either extreme on 155 of 156 Seattle decisions. Its seven fewer rain detections and two fewer CO₂ detections relative to fixed reserve outweigh the single extra fertility detection in this sample. Dynamic pricing made 14 neural calls, all on CO₂, and changed no source's average dynamic recall. Keep the fixed reserve as the reference when target reads are constrained. The extra reserve policy took 545 serialized bytes per fold. CPU measurements varied on a shared host, including between arms that selected the same rows. A claim of compute savings would require independent timing replications.
