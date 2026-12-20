CREATE TABLE IF NOT EXISTS migration (
    version INTEGER NOT NULL CHECK(version=1),
    source TEXT NOT NULL,
    workspace TEXT NOT NULL,
    product TEXT NOT NULL,
    revision TEXT NOT NULL UNIQUE,
    active INTEGER NOT NULL,
    changed INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(source, workspace, product, revision)
);
CREATE UNIQUE INDEX IF NOT EXISTS single_owner ON migration(active) WHERE active=1;
CREATE TABLE IF NOT EXISTS legacy_record (
    revision TEXT NOT NULL REFERENCES migration(revision),
    kind TEXT NOT NULL,
    id TEXT NOT NULL,
    body TEXT NOT NULL,
    PRIMARY KEY(revision, kind, id)
);
CREATE TABLE IF NOT EXISTS migrated_link (
    revision TEXT NOT NULL REFERENCES migration(revision),
    id TEXT NOT NULL,
    action TEXT NOT NULL,
    PRIMARY KEY(revision, id)
);
