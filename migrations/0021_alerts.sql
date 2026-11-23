CREATE TABLE alerts (
    id          INTEGER PRIMARY KEY,
    cluster_id  INTEGER NOT NULL UNIQUE,
    checked_at  INTEGER NOT NULL,
    confirmed   INTEGER NOT NULL,
    reply       TEXT,
    sent_at     INTEGER,
    delivered   INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE push_subscriptions (
    endpoint   TEXT PRIMARY KEY,
    p256dh     TEXT NOT NULL,
    auth       TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

INSERT INTO settings (key, value_json) VALUES
    ('alert_model',      '"gemini-3.6-flash"'),
    ('vapid_subject',    '"https://news.ytyz.ca"');
