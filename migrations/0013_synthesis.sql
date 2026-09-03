CREATE TABLE syntheses (
    id               INTEGER PRIMARY KEY,
    cluster_id       INTEGER NOT NULL REFERENCES clusters (id),
    version          INTEGER NOT NULL,
    model            TEXT    NOT NULL,
    created_at       INTEGER NOT NULL,
    source_hash      TEXT    NOT NULL,
    status           TEXT    NOT NULL CHECK (status IN ('ok', 'fallback')),
    body_json        TEXT,
    error            TEXT,
    new_segment_ids  TEXT,
    translation_json TEXT,
    UNIQUE (cluster_id, version)
);

CREATE INDEX syntheses_cluster ON syntheses (cluster_id, version DESC);

CREATE TABLE usage (
    day           TEXT    NOT NULL,
    stage         TEXT    NOT NULL,
    model         TEXT    NOT NULL,
    calls         INTEGER NOT NULL DEFAULT 0,
    input_tokens  INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (day, stage, model)
);

INSERT INTO settings (key, value_json) VALUES
    ('synth_model',             '"gemini-3.8-flash"'),
    ('synth_max_segment_words', '60'),
    ('synth_per_run',           '8'),
    ('gateway_id',              '"news"');
