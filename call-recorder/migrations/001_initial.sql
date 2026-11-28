CREATE TABLE accounts (
    id TEXT PRIMARY KEY NOT NULL,
    phone TEXT NOT NULL UNIQUE,
    document TEXT NOT NULL
);

CREATE TABLE calls (
    id TEXT PRIMARY KEY NOT NULL,
    account_id TEXT NOT NULL REFERENCES accounts (id),
    upstream_id TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    active BOOLEAN NOT NULL CHECK (active IN (0, 1)),
    document TEXT NOT NULL,
    UNIQUE (account_id, upstream_id)
);

CREATE UNIQUE INDEX calls_active_slot ON calls (account_id) WHERE active = 1;
CREATE INDEX calls_history ON calls (active, started_at DESC, id DESC);
CREATE INDEX calls_account_history ON calls (account_id, active, started_at DESC, id DESC);

