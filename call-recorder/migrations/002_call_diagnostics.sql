CREATE TABLE call_diagnostics (
    call_id TEXT PRIMARY KEY NOT NULL REFERENCES calls(id) ON DELETE CASCADE,
    document TEXT NOT NULL
);
