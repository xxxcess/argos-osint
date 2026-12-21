CREATE TABLE IF NOT EXISTS matches (
    id TEXT PRIMARY KEY NOT NULL,
    created TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    head INTEGER NOT NULL,
    resumable INTEGER NOT NULL CHECK (resumable IN (0,1)),
    -- Bit 0 allows Player 1, bit 1 allows Player 2. Public is always available.
    perspectives INTEGER NOT NULL CHECK (perspectives BETWEEN 0 AND 3)
);
CREATE TABLE IF NOT EXISTS frames (
    game TEXT NOT NULL REFERENCES matches(id),
    revision INTEGER NOT NULL,
    turn INTEGER NOT NULL,
    state TEXT NOT NULL,
    hash TEXT NOT NULL,
    events TEXT NOT NULL,
    actor TEXT,
    command TEXT,
    receipt TEXT,
    closed TEXT,
    PRIMARY KEY(game, revision)
);
CREATE INDEX IF NOT EXISTS closed_turns ON frames(game, turn) WHERE closed IS NOT NULL;
PRAGMA user_version = 1;
