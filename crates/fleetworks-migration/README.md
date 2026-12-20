# Product history handoff

The Embedded companion owns the legacy store. The standalone player opens
only its private SQLite database. This library is linked into Embedded via
the core crate's `embedded` feature. The network server has no migration route.

## BBK

1. Pause any active Classic matches. Close the standalone player. Connect
   Venture to the registered Embedded workspace. In the BBK hub, select
   **Migrate workstation saves**. The native IPC request contains only
   `migrate` or `rollback`. The companion checks registration, activity
   access, interactive submission and maintenance permission.
2. Embedded snapshots the seven BBK tables under one transaction. It selects
   children through the registered owner's session IDs. The inventory digest
   covers the original private state, metadata and typed links' source IDs.
   The product directory is under the user data root at
   `Fleetworks/bbk/<workspace>`. The key hashes the registered deployment,
   a zero byte and the workstation ID in that order.
3. The owner takes the same exclusive instance lock as BBK. It checks
   capacity and saves a verified `backup-v1-<digest>.json` beside the
   destination. Treat this file as private match history. It contains the
   live random state and both teams' records. Never attach it to diagnostics.
4. Schema 24 fences legacy writes by owner. A concurrent change invalidates
   the inventory before publication. One SQLite transaction journals the
   revision, stores the originals and projects the live head and available
   turn snapshots into the player's tables. It checks the rows, hashes and
   record counts before commit. Missing intermediate frames stay missing.
   Original games are retained in Embedded. The marker `.bbk-migrated`
   tells Venture where to route BBK links. It grants no access.
5. After interruption, close the player and retry with the same registered
   workspace. The owner compares digests and repairs a missing marker after
   a committed transaction. A conflicting ID or invalid backup stops the
   operation. Preserve both stores if recovery fails.

**Return saves to workstation** removes only the imported projection and
releases the Embedded write fence after verifying an unchanged handoff.
Any later match or frame write blocks rollback, including a new game.
Reconciliation of newer progress requires a separate recovery process.
This action keeps the backup and journal. It does not downgrade the
Embedded schema or erase the standalone player's other matches.

## Vigil

Embedded remains authoritative for the two bounded history rings, warning
review, policy receipts and hourly totals. The archive adapter accepts a
checkpoint from a stopped collector under a current registration, with a
separate allowlist for job references. It checks the slot bounds and stores
both original rings alongside a deduplicated observation index. Missing
observations stay missing. No launch or install invokes an export. The
archive is for staging only and has no automatic cutover or standalone
authorization path.

## Scoped checks

```sh
python3 scripts/agent_cargo.py test --locked -p fleetworks-migration
python3 scripts/agent_cargo.py test --locked -p argos-osint-core --features embedded --lib storage::migration
```

The first suite exercises SQLite with synthetic records. The second uses
an isolated Embedded repository and covers the write fence across owners.
