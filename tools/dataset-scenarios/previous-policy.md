# What the 396 useful selections measured

The sampled Deep Sets policy chose one supported analysis in 396 of 480 held-out synthetic cases. It chose Change Investigation 169 times (42.7% of those 396) and Entity Link Review 227 times (57.3%). It made no selection in 84 cases. In 21 of those, the planner offered no eligible candidate. In 63, no candidate exceeded the model threshold.

The label measures whether the analysis produced a supported output. Change required an observed comparison on the full source with successful analysis, verification and publication. A stable result could qualify. Link review required a top pair with matching values in both identifier fields within the first 4,096 rows, also passing those stages. Such a match warrants review and does not prove identity.

## Which patterns led to which decisions?

Each cell gives **change / link / no selection** across 20 cases. Each row covers 80 cases.

| Time pattern | Paired identifiers | Partially paired | Disjoint pairs | Unique identifiers | Total |
|---|---:|---:|---:|---:|---:|
| Within-group increase | 2 / 18 / 0 | 4 / 16 / 0 | 20 / 0 / 0 | 20 / 0 / 0 | 46 / 34 / 0 |
| Group mix shift | 1 / 19 / 0 | 1 / 19 / 0 | 20 / 0 / 0 | 20 / 0 / 0 | 42 / 38 / 0 |
| One later record | 0 / 20 / 0 | 0 / 20 / 0 | 0 / 0 / 20 | 0 / 0 / 20 | 0 / 40 / 40 |
| Later missing values | 2 / 18 / 0 | 3 / 17 / 0 | 17 / 0 / 3 | 19 / 0 / 1 | 41 / 35 / 4 |
| Week skipped | 0 / 20 / 0 | 0 / 20 / 0 | 0 / 0 / 20 | 0 / 0 / 20 | 0 / 40 / 40 |
| Balanced | 0 / 20 / 0 | 0 / 20 / 0 | 20 / 0 / 0 | 20 / 0 / 0 | 40 / 40 / 0 |
| **Total** | **5 / 115 / 0** | **8 / 112 / 0** | **77 / 0 / 43** | **79 / 0 / 41** | **169 / 227 / 84** |

- Repeated, corroborating identifiers accounted for every link selection. With disjoint or unique identifiers, the system selected change in 156 of 240 cases and deferred in 84.
- A skipped week prevented the planner from offering change. A sparse second week still produced a candidate, but none met the usefulness criterion or cleared the threshold. Those two conditions explain 80 of the 84 deferrals.
- Change alone was supported in 156 cases and links alone in 81. When both were supported, link review won 146 of 159 (91.8%). Of the 13 change wins, 12 outranked a link above threshold and one had no link above threshold. The labels assign no relative value to two successful analyses.

## Schema and value types

| Header set in generator order | Cases | Change | Link | No selection | Link wins when both useful |
|---|---:|---:|---:|---:|---:|
| `event_time`, `region`, `delivery_minutes`, `supplier_name`, `contact_domain` | 229 | 73 | 118 | 38 | 65 / 71 |
| `date`, `site`, `cost`, `vendor_code`, `address` | 251 | 96 | 109 | 46 | 81 / 88 |

Both schemas used August 2026 ISO dates, 2–11 categorical groups, a nullable integer measure (observed range 6–363), and two string identifiers like `supplier-5` and `domain-5`. The `address` column held the same generated tokens as `contact_domain`. The 450 cases with at least one missing measure yielded 158 change, 215 link and 77 no selection. The other 30 yielded 11, 12 and 7. The naming variants share one underlying structure. Their case mix differs, so these counts cannot isolate the effects of field names or value types.

## Scope of this result

The model saw a stable 256-row sample plus full-profile summaries. In cases with two useful options, it chose link review 143 of 150 times below 4,096 rows and 3 of 9 times at or above that boundary. The larger group is too small to establish a size effect. All 24 pattern combinations appeared in training and testing. Future evaluation should hold out entire structures and include independent real datasets.

Replayed the frozen `analysis-sampled.json` checkpoint from revision `eb2841280f9f94802c3453055d28386b00a62fcc` on seeds 20,000–20,479. The 2,880-case export matched the checkpoint SHA-256 for the fixture file. Header assignments were reconstructed from the generator's 64-bit random sequence, cross-checking row counts and the available date and measurement summaries.
