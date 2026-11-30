CREATE TABLE dashboard_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    openrouter_key TEXT,
    transcription_model TEXT,
    password_hash TEXT
);

INSERT INTO dashboard_settings (id) VALUES (1);
