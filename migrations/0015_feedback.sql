CREATE TABLE feedback (
    id            INTEGER PRIMARY KEY,
    cluster_id    INTEGER,
    article_id    INTEGER,
    kind          TEXT    NOT NULL CHECK (kind IN ('explicit', 'implicit', 'onboarding')),
    reason        TEXT    NOT NULL,
    value         REAL    NOT NULL,
    undo          INTEGER NOT NULL DEFAULT 0,
    subtopic      TEXT,
    category      TEXT,
    source_ids    TEXT,
    author_ids    TEXT,
    content_types TEXT,
    centroid      BLOB,
    created_at    INTEGER NOT NULL
);

CREATE INDEX feedback_cluster ON feedback (cluster_id, reason);
CREATE INDEX feedback_category ON feedback (category, created_at);

DROP TABLE weights;

CREATE TABLE weights (
    entity_type TEXT    NOT NULL CHECK (entity_type IN ('topic', 'source', 'author', 'category', 'importance_bias', 'content_type_bias')),
    entity_id   TEXT    NOT NULL,
    weight      REAL    NOT NULL DEFAULT 0,
    n_obs       INTEGER NOT NULL DEFAULT 0,
    updated_at  INTEGER NOT NULL,
    PRIMARY KEY (entity_type, entity_id)
);

ALTER TABLE reading ADD COLUMN implicit_done INTEGER NOT NULL DEFAULT 0;

INSERT INTO settings (key, value_json) VALUES
    ('long_dwell_min_ms',      '60000'),
    ('profile_min_ratings',    '10'),
    ('profile_half_life_days', '60'),
    ('onboarding_size',        '80');
