# Held-out table acquisition

Run `OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 python learn_tables.py` here. Outputs in `learned/table*.csv` include individual trials, means and training costs. Seeds 84000–84011 vary the sampling order on three fixed archives. They do not create new independent sources. This experiment holds acquisition at 75% to identify the contribution of neural ranking independently of stopping.

Discovery means reading a missing value (weekly CO₂, fertility) or a day with precipitation ≥25 mm (Seattle). The stat arm repeats the prior protected statistical path with no side reads. Reserve diverts 20% of focused work to low-support blocks, on top of the shared random exploration and representative sample. Neural adds a 12-unit MLP ranker to reserve. Priced only invokes that ranker if predicted incremental hits exceed 0.1 per additional millisecond of process CPU, an experimental price. All four pay identical observation costs. Seattle fixed75 also reads wind and both temperatures for every row. Elsewhere fixed75 equals stat. Direct scans the target once.

Each fold excludes an entire archive from both models. On the two training sources, train the ranker on one and compare it with statistical ranking on the other, then swap. Six training placements per direction give 156 paired decisions on reserve paths. A two-output ridge regression learns the immediate difference in discoveries and measured ranking CPU from candidate count, focus fraction, progress, cheap score mean and spread, and observed hit rate. It does not estimate downstream returns. Final ranks train on both non-test sources. This cross-task transfer can fail when training on missingness and testing on rainfall. The gate can also encounter paths absent in training. Verification covers folded linear predictions, disjoint folds, restored counts, cap and byte accounting, duplicate reads and matching historical baseline hits and reads when acquisition/real.csv is available.

Online timing includes sampling, cue construction, pricing, ranking, summary serialization and one flush/fsync (middle of three writes by CPU with paired wall time). Each preloaded float64 cell costs eight bytes including missing cells. File loading, terminal scoring, and readback checks are excluded. Fits separately report CPU, training reads including counterfactual scoring, and serialized model size. Prediction assumes resident models. Retained answer size excludes temporary masks, permutations and candidate features that scale with table length. Each summary keeps at most 16 hit IDs plus counts and statistics. Sampled arms keep a second summary for a representative mean. Recall counts all detected hits, including those whose IDs have expired. Timing and learned choices can vary with machine load.

## Results

Mean over twelve placements. CPU includes persistence. The Seattle fixed75 control includes three full proxy columns. Each file used 4,096 allocated bytes on this filesystem. Model parameters and gate together added 9,498 serialized bytes per fold.

|Table|Arm|Recall %|Reads|Input B|Answer B|CPU ms|Wall ms|Rank calls|
|---|---|---:|---:|---:|---:|---:|---:|---:|
|fertility|direct|100.00|11388|91104|184|49.28|52.16|0.00|
|fertility|neural|99.97|8541|68328|368|134.29|138.36|13.00|
|fertility|priced|99.95|8541|68328|368|81.89|84.44|0.00|
|fertility|reserve|99.95|8541|68328|368|83.36|85.43|0.00|
|fertility|stat|99.94|8541|68328|368|71.37|73.45|0.00|
|seattle_blind|direct|100.00|1461|11688|184|4.39|6.06|0.00|
|seattle_blind|fixed75|98.04|5479|43832|368|22.62|24.48|0.00|
|seattle_blind|neural|75.49|1096|8768|368|17.20|18.53|13.00|
|seattle_blind|priced|77.45|1096|8768|368|12.75|14.45|0.00|
|seattle_blind|reserve|77.45|1096|8768|368|10.93|12.12|0.00|
|seattle_blind|stat|76.47|1096|8768|368|9.52|11.24|0.00|
|weekly_co2|direct|100.00|2284|18272|184|8.46|11.47|0.00|
|weekly_co2|neural|98.45|1713|13704|368|35.63|37.94|13.00|
|weekly_co2|priced|98.31|1713|13704|368|23.55|24.99|1.25|
|weekly_co2|reserve|98.45|1713|13704|368|18.96|21.15|0.00|
|weekly_co2|stat|98.31|1713|13704|368|16.57|18.30|0.00|

The reserve added four Seattle discoveries in total across the twelve runs. Always ranking with the network lost eight relative to reserve. Pricing invoked the network on 15 of 468 batches, all on CO₂, where it lost one discovery relative to reserve. Small differences between runs with identical acquisition paths reflect timing noise. These results favor a statistical reserve under a hard read cap. A direct scan used less CPU and retained storage on every source, with higher target reads. It also beat Seattle proxy screening on total reads. This comparison assumes equally priced local cells and does not measure remote I/O.
