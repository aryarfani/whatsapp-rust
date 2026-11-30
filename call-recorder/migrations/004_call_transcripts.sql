CREATE TABLE call_transcripts (
    call_id TEXT PRIMARY KEY NOT NULL REFERENCES calls(id) ON DELETE CASCADE,
    text TEXT NOT NULL
);
