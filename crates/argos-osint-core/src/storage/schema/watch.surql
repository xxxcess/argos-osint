-- One append guard per registered workstation. The next slots follow commit
-- order even if IDs are sparse or the wall clock changes.
DEFINE TABLE IF NOT EXISTS watch_head SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS last_id ON watch_head TYPE int;
DEFINE FIELD IF NOT EXISTS next_slot ON watch_head TYPE int;
DEFINE FIELD IF NOT EXISTS next_warning ON watch_head TYPE int;
DEFINE FIELD IF NOT EXISTS latest_hour ON watch_head TYPE int;

-- The warning ring preserves cases across bursts of ordinary observations.
-- Review status lives outside the immutable event and decision payload.
DEFINE TABLE IF NOT EXISTS watch_entry SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS owner ON watch_entry TYPE string;
DEFINE FIELD IF NOT EXISTS warning_ring ON watch_entry TYPE bool;
DEFINE FIELD IF NOT EXISTS observation_id ON watch_entry TYPE int;
DEFINE FIELD IF NOT EXISTS is_warning ON watch_entry TYPE bool;
DEFINE FIELD IF NOT EXISTS reviewed ON watch_entry TYPE bool;
DEFINE FIELD IF NOT EXISTS payload ON watch_entry TYPE string;
DEFINE INDEX IF NOT EXISTS watch_entry_history ON watch_entry FIELDS owner, warning_ring, observation_id;
DEFINE INDEX IF NOT EXISTS watch_entry_review ON watch_entry FIELDS owner, observation_id;

-- One record per active UTC hour. Never mix counters across interface contexts.
DEFINE TABLE IF NOT EXISTS watch_hour SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS owner ON watch_hour TYPE string;
DEFINE FIELD IF NOT EXISTS start_ms ON watch_hour TYPE int;
DEFINE FIELD IF NOT EXISTS payload ON watch_hour TYPE string;
DEFINE INDEX IF NOT EXISTS watch_hour_history ON watch_hour FIELDS owner, start_ms;
