CREATE TABLE hosts (
    host              TEXT PRIMARY KEY,
    robots_txt        TEXT,
    robots_fetched_at INTEGER,
    blocked_until     INTEGER NOT NULL DEFAULT 0
);

ALTER TABLE articles ADD COLUMN checked_at INTEGER;
ALTER TABLE articles ADD COLUMN fetch_note TEXT;

INSERT INTO settings (key, value_json) VALUES
    ('page_max_bytes',        '3000000'),
    ('robots_ttl_hours',      '24'),
    ('recheck_days',          '7'),
    ('wayback_max_snapshots', '5');
