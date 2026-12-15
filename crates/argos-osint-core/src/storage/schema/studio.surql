-- Personal cases are separate from immutable analysis products and harness investigations.
DEFINE TABLE IF NOT EXISTS studio_case SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS owner ON studio_case TYPE string;
DEFINE FIELD IF NOT EXISTS case_id ON studio_case TYPE string;
DEFINE FIELD IF NOT EXISTS payload ON studio_case TYPE string;
DEFINE INDEX IF NOT EXISTS studio_case_page ON studio_case FIELDS owner, case_id UNIQUE;

-- One active disposition per exact finding in a registered workstation.
DEFINE TABLE IF NOT EXISTS studio_review SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS owner ON studio_review TYPE string;
DEFINE FIELD IF NOT EXISTS entry_key ON studio_review TYPE string;
DEFINE FIELD IF NOT EXISTS reviewed ON studio_review TYPE bool;
DEFINE FIELD IF NOT EXISTS payload ON studio_review TYPE string;
DEFINE INDEX IF NOT EXISTS studio_review_page ON studio_review FIELDS owner, reviewed, entry_key;

-- Admission receipt and mutation share a transaction.
DEFINE TABLE IF NOT EXISTS studio_request SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS body_hash ON studio_request TYPE string;
DEFINE FIELD IF NOT EXISTS target_id ON studio_request TYPE string;
