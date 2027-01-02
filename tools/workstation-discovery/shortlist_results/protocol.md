# Shortlist protocol frozen before evaluating new windows

The public sources, checksums and accepted field roles in fresh_sources.json were fixed after inspecting schemas and sample records and before running field selection or grading on those records. No table will be discarded based on its outcome. All seven are distinct from the historical panel. The source selection is deliberate, not random.

Normalize dates to ISO days. Build NYC departure date from local year, month and day, use ISO Mondays for Ansett weeks, parse strike dates as US dates, and leave existing ISO dates intact. Remove AAPL observations to avoid overlap with the earlier Apple test table. Within each date take up to four records (12 per Ansett week) by ascending SHA-256 of their original CSV row arrays. Sort by date, then this hash. Use the first 1,600 sampled records per table, non-overlapping blocks of 80 with a final block included only if at least 60. Keep incomplete weeks. Check for whole-file or sampled row overlap. Evaluate separately from the original 395 test windows.

Use the frozen historical selector and weights from Workstation-Lab. Keep the original up-to-three ordered choices as the only candidates. No insertion, deletion or abstention change is allowed. Freeze all training on the same eight historical training sources as real_panel.py, using its 53 observed features, grouped 15-neighbor readout and independent mix-role oracle. Do not use freshness labels in scoring. Fit projection pursuit separately for seeds 42, 137 and 941.

- Cached returns the original list.
- Single sorts the list by score for seed 42.
- Mean sorts by the unweighted arithmetic mean of all three scores.
- Unanimous moves a challenger to first place only when all three seeds rank it first.
- Selective moves the same challenger to first when at least two seeds rank it first and each gives it a margin of at least 0.10 over the incumbent.

Rank recurring candidates ahead of nonrecurring candidates for every proposed new winner. Preserve the original order in score ties, including the incumbent. For promotion rules, retain the relative order of the remaining options. Cache-only inference and singleton lists require no scoring.

Score valid first offers, overall top-one accuracy including correct abstention, precision among offers, top-one and top-three coverage among eligible blocks, list precision, and paired gains and losses versus cached. Break results down by table. Require identical candidate membership and unchanged hit at three. Repeat warm timed passes three times, rotating order. Include column profiling, proposals and ranking. Exclude parsing, fitting and grading. Use one numerical worker.
