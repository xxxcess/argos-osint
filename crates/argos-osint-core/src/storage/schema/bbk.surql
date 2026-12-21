-- BBK sessions: scoped to one registered workstation, outside the OSINT memory graph.
-- `state_json` is the private live head (RNG checkpoint included); it never leaves the companion.
DEFINE TABLE IF NOT EXISTS bbk_session SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS owner ON bbk_session TYPE string;
DEFINE FIELD IF NOT EXISTS name ON bbk_session TYPE string;
DEFINE FIELD IF NOT EXISTS created_at ON bbk_session TYPE string;
DEFINE FIELD IF NOT EXISTS sort_key ON bbk_session TYPE string;
DEFINE FIELD IF NOT EXISTS status ON bbk_session TYPE string;
DEFINE FIELD IF NOT EXISTS turns ON bbk_session TYPE int DEFAULT 0;
DEFINE FIELD IF NOT EXISTS outcome ON bbk_session TYPE option<string>;
DEFINE FIELD IF NOT EXISTS autopilot_units ON bbk_session TYPE int DEFAULT 0;
DEFINE FIELD IF NOT EXISTS revision ON bbk_session TYPE int;
DEFINE FIELD IF NOT EXISTS ruleset ON bbk_session TYPE int;
DEFINE FIELD IF NOT EXISTS engine ON bbk_session TYPE int;
DEFINE FIELD IF NOT EXISTS state_schema ON bbk_session TYPE int;
DEFINE FIELD IF NOT EXISTS state_json ON bbk_session TYPE string;
DEFINE FIELD IF NOT EXISTS updated_ms ON bbk_session TYPE int;
DEFINE INDEX IF NOT EXISTS bbk_session_owner ON bbk_session FIELDS owner, sort_key;

-- One immutable snapshot per closed unit turn; turn 0 is the deployed board.
DEFINE TABLE IF NOT EXISTS bbk_turn SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS session ON bbk_turn TYPE string;
DEFINE FIELD IF NOT EXISTS turn ON bbk_turn TYPE int;
DEFINE FIELD IF NOT EXISTS unit ON bbk_turn TYPE string;
DEFINE FIELD IF NOT EXISTS controller ON bbk_turn TYPE string;
DEFINE FIELD IF NOT EXISTS source ON bbk_turn TYPE string;
DEFINE FIELD IF NOT EXISTS revision ON bbk_turn TYPE int;
DEFINE FIELD IF NOT EXISTS previous_turn ON bbk_turn TYPE option<int>;
DEFINE FIELD IF NOT EXISTS last_event ON bbk_turn TYPE int;
DEFINE FIELD IF NOT EXISTS ruleset ON bbk_turn TYPE int;
DEFINE FIELD IF NOT EXISTS engine ON bbk_turn TYPE int;
DEFINE FIELD IF NOT EXISTS state_schema ON bbk_turn TYPE int;
DEFINE FIELD IF NOT EXISTS state_hash ON bbk_turn TYPE string;
DEFINE FIELD IF NOT EXISTS state_json ON bbk_turn TYPE string;
DEFINE INDEX IF NOT EXISTS bbk_turn_session_turn ON bbk_turn FIELDS session, turn UNIQUE;

-- One row per accepted atomic action; the request ID makes retries idempotent.
DEFINE TABLE IF NOT EXISTS bbk_action SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS session ON bbk_action TYPE string;
DEFINE FIELD IF NOT EXISTS request_id ON bbk_action TYPE string;
DEFINE FIELD IF NOT EXISTS batch ON bbk_action TYPE string;
DEFINE FIELD IF NOT EXISTS unit ON bbk_action TYPE string;
DEFINE FIELD IF NOT EXISTS source ON bbk_action TYPE string;
DEFINE FIELD IF NOT EXISTS command ON bbk_action TYPE string;
DEFINE FIELD IF NOT EXISTS revision_before ON bbk_action TYPE int;
DEFINE FIELD IF NOT EXISTS revision_after ON bbk_action TYPE int;
DEFINE FIELD IF NOT EXISTS created_ms ON bbk_action TYPE int;
DEFINE INDEX IF NOT EXISTS bbk_action_request ON bbk_action FIELDS session, request_id UNIQUE;
DEFINE INDEX IF NOT EXISTS bbk_action_batch ON bbk_action FIELDS session, batch;

-- One Auto pilot plan selection per row (versioned record JSON: view packet, shortlist,
-- choice, source, fallback reason, latency, steps run). Written right after the plan's
-- actions commit; keyed by the revision the shortlist was issued at.
DEFINE TABLE IF NOT EXISTS bbk_decision SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS session ON bbk_decision TYPE string;
DEFINE FIELD IF NOT EXISTS turn ON bbk_decision TYPE int;
DEFINE FIELD IF NOT EXISTS revision ON bbk_decision TYPE int;
DEFINE FIELD IF NOT EXISTS unit ON bbk_decision TYPE string;
DEFINE FIELD IF NOT EXISTS version ON bbk_decision TYPE int;
DEFINE FIELD IF NOT EXISTS record_json ON bbk_decision TYPE string;
DEFINE FIELD IF NOT EXISTS created_ms ON bbk_decision TYPE int;
DEFINE INDEX IF NOT EXISTS bbk_decision_session_turn ON bbk_decision FIELDS session, turn;

-- Durable ordered event log with causal parents (mid-turn recovery and replay).
DEFINE TABLE IF NOT EXISTS bbk_event SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS session ON bbk_event TYPE string;
DEFINE FIELD IF NOT EXISTS seq ON bbk_event TYPE int;
DEFINE FIELD IF NOT EXISTS turn ON bbk_event TYPE int;
DEFINE FIELD IF NOT EXISTS revision ON bbk_event TYPE int;
DEFINE FIELD IF NOT EXISTS payload ON bbk_event TYPE string;
DEFINE INDEX IF NOT EXISTS bbk_event_session_seq ON bbk_event FIELDS session, seq UNIQUE;
DEFINE INDEX IF NOT EXISTS bbk_event_session_turn ON bbk_event FIELDS session, turn;

-- Stable entities (units, fields, ghosts, bombs, cells) and versioned relations per turn.
DEFINE TABLE IF NOT EXISTS bbk_entity SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS session ON bbk_entity TYPE string;
DEFINE FIELD IF NOT EXISTS entity ON bbk_entity TYPE string;
DEFINE FIELD IF NOT EXISTS kind ON bbk_entity TYPE string;
DEFINE FIELD IF NOT EXISTS visibility ON bbk_entity TYPE string;
DEFINE INDEX IF NOT EXISTS bbk_entity_session ON bbk_entity FIELDS session, entity UNIQUE;
DEFINE TABLE IF NOT EXISTS bbk_relation TYPE RELATION IN bbk_entity OUT bbk_entity SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS session ON bbk_relation TYPE string;
DEFINE FIELD IF NOT EXISTS kind ON bbk_relation TYPE string;
DEFINE FIELD IF NOT EXISTS turn ON bbk_relation TYPE int;
DEFINE FIELD IF NOT EXISTS source_revision ON bbk_relation TYPE int;
DEFINE FIELD IF NOT EXISTS visibility ON bbk_relation TYPE string;
DEFINE FIELD IF NOT EXISTS version ON bbk_relation TYPE int;
DEFINE FIELD IF NOT EXISTS payload ON bbk_relation TYPE string;
DEFINE INDEX IF NOT EXISTS bbk_relation_session_turn ON bbk_relation FIELDS session, turn;

-- Every legacy writer and handoff writes this same revision fence.
DEFINE TABLE IF NOT EXISTS bbk_owner SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS rev ON bbk_owner TYPE int;
DEFINE FIELD IF NOT EXISTS frozen ON bbk_owner TYPE option<string>;
