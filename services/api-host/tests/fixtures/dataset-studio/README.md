# Dataset Studio regression fixtures

These are the synthetic delivery, supplier and churn CSVs from the Assistant and Dataset Studio handoff. The delivery file is compressed for repository storage. Decompression preserves the original bytes. Linux native CI runs the dedicated dataset_studio integration test against the packaged Embedded companion.

| Fixture | Rows | Expected evidence |
|---|---:|---|
| delivery_events.csv.gz | 48,000 | North mean increases from 54 to 72 minutes, with 6,000 deliveries per week. |
| suppliers.csv | 8 | S01 and S02 share 18 Bay St and pier.example, with different tax IDs. This supports a candidate, with identity unresolved. |
| churn.csv | 1,200 | Cancellation date is present for all 240 positive labels and zero of 960 negatives. Dates follow the prediction cutoff. |
