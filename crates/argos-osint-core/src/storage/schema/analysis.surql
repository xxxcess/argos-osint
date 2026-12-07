-- Only a completed, verified import exposes a descriptor. Its rows are
-- immutable and ordered by dataset identity plus logical CSV row number.
DEFINE TABLE IF NOT EXISTS analysis_dataset SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS owner ON analysis_dataset TYPE string;
DEFINE FIELD IF NOT EXISTS title ON analysis_dataset TYPE string;
DEFINE FIELD IF NOT EXISTS revision ON analysis_dataset TYPE string;
DEFINE FIELD IF NOT EXISTS fields ON analysis_dataset TYPE array<string>;
DEFINE FIELD IF NOT EXISTS row_count ON analysis_dataset TYPE int;
DEFINE FIELD IF NOT EXISTS rows_written ON analysis_dataset TYPE int;
DEFINE FIELD IF NOT EXISTS ready ON analysis_dataset TYPE bool;
DEFINE FIELD IF NOT EXISTS source_hash ON analysis_dataset TYPE string;
DEFINE FIELD IF NOT EXISTS source_bytes ON analysis_dataset TYPE int;
DEFINE FIELD IF NOT EXISTS delimiter ON analysis_dataset TYPE string;
DEFINE FIELD IF NOT EXISTS imported_at ON analysis_dataset TYPE datetime;
DEFINE INDEX IF NOT EXISTS analysis_dataset_owner ON analysis_dataset FIELDS owner, ready;

DEFINE TABLE IF NOT EXISTS analysis_csv_row SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS cells ON analysis_csv_row TYPE array<string>;

-- The public BBK session list is mutable. A revision changes with only the
-- fields that the authorized sessions adapter exposes, inside the source write.
DEFINE TABLE IF NOT EXISTS analysis_bbk_head SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS generation ON analysis_bbk_head TYPE int;
DEFINE EVENT IF NOT EXISTS analysis_bbk_session_changed ON bbk_session
WHEN $event = 'CREATE' OR ($event = 'UPDATE' AND (
    $before.status != $after.status OR $before.turns != $after.turns
    OR ($before.outcome ?? '') != ($after.outcome ?? '')
)) THEN {
    UPSERT type::record('analysis_bbk_head', $after.owner)
        SET generation=(generation ?? 0)+1 RETURN NONE;
};
DEFINE EVENT IF NOT EXISTS analysis_bbk_session_removed ON bbk_session
WHEN $event = 'DELETE' THEN {
    UPSERT type::record('analysis_bbk_head', $before.owner)
        SET generation=(generation ?? 0)+1 RETURN NONE;
};

-- The Jobs row owns execution. This is the checkpoint and evidence snapshot
-- for a single job and is retired with its job history.
DEFINE TABLE IF NOT EXISTS analysis_run SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS owner ON analysis_run TYPE string;
DEFINE FIELD IF NOT EXISTS scope_hash ON analysis_run TYPE string;
DEFINE FIELD IF NOT EXISTS lens ON analysis_run TYPE string;
DEFINE FIELD IF NOT EXISTS covered ON analysis_run TYPE int;
DEFINE FIELD IF NOT EXISTS saved_at ON analysis_run TYPE datetime;
DEFINE FIELD IF NOT EXISTS payload ON analysis_run TYPE string;
DEFINE INDEX IF NOT EXISTS analysis_run_scope ON analysis_run FIELDS owner, scope_hash, lens, saved_at;
DEFINE INDEX IF NOT EXISTS analysis_run_owner ON analysis_run FIELDS owner;
DEFINE EVENT IF NOT EXISTS analysis_run_retired ON job WHEN $event = 'DELETE' THEN {
    DELETE type::record('analysis_run', record::id($before.id)) RETURN NONE;
};
