CREATE TABLE translations (
    article_id INTEGER NOT NULL,
    scope      TEXT    NOT NULL CHECK (scope IN ('title', 'article')),
    language   TEXT    NOT NULL,
    texts_json TEXT    NOT NULL,
    truncated  INTEGER NOT NULL DEFAULT 0,
    model      TEXT    NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (article_id, scope)
);

INSERT INTO settings (key, value_json) VALUES
    ('translate_model',          '"gemini-3.6-flash"'),
    ('translate_max_chars',      '12000'),
    ('translate_titles_per_run', '20');
