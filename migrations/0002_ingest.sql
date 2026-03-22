CREATE TABLE sources (
    id                   INTEGER PRIMARY KEY,
    name                 TEXT    NOT NULL,
    url                  TEXT    NOT NULL UNIQUE,
    kind                 TEXT    NOT NULL DEFAULT 'rss'
                         CHECK (kind IN ('rss', 'atom', 'json', 'api', 'email', 'gnews_query')),
    language             TEXT,
    country              TEXT,
    category_hint        TEXT,
    fetch_interval_min   INTEGER NOT NULL DEFAULT 15,
    etag                 TEXT,
    last_modified        TEXT,
    last_status          INTEGER,
    last_fetched_at      INTEGER,
    next_fetch_at        INTEGER NOT NULL DEFAULT 0,
    consecutive_failures INTEGER NOT NULL DEFAULT 0,
    enabled              INTEGER NOT NULL DEFAULT 1,
    state_media          INTEGER NOT NULL DEFAULT 0,
    state_aligned        INTEGER NOT NULL DEFAULT 0,
    paywalled            INTEGER NOT NULL DEFAULT 0,
    primary_source       INTEGER NOT NULL DEFAULT 0,
    opinion_default      INTEGER NOT NULL DEFAULT 0,
    always_classify      INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX sources_due ON sources (enabled, next_fetch_at);

CREATE TABLE authors (
    id              INTEGER PRIMARY KEY,
    name_normalized TEXT NOT NULL UNIQUE,
    display_name    TEXT NOT NULL,
    status          TEXT NOT NULL DEFAULT 'neutral'
                    CHECK (status IN ('favourite', 'neutral', 'blocked'))
);

CREATE TABLE articles (
    id             INTEGER PRIMARY KEY,
    source_id      INTEGER NOT NULL REFERENCES sources (id),
    author_id      INTEGER REFERENCES authors (id),
    cluster_id     INTEGER,
    url            TEXT    NOT NULL,
    url_hash       TEXT    NOT NULL UNIQUE,
    guid           TEXT,
    title          TEXT    NOT NULL,
    published_at   INTEGER NOT NULL,
    fetched_at     INTEGER NOT NULL,
    language       TEXT,
    content_text   TEXT,
    content_origin TEXT    NOT NULL DEFAULT 'feed'
                   CHECK (content_origin IN ('feed', 'extracted', 'wayback')),
    fetch_status   TEXT    NOT NULL DEFAULT 'ok'
                   CHECK (fetch_status IN ('ok', 'excerpt', 'blocked', 'paywalled')),
    word_count     INTEGER,
    images_json    TEXT,
    removed_at     INTEGER,
    wayback_url    TEXT,
    category       TEXT,
    subtopic       TEXT,
    importance     INTEGER,
    content_type   TEXT,
    is_breaking    INTEGER,
    prefilter_sim  REAL
);

CREATE INDEX articles_published ON articles (published_at DESC, id DESC);
CREATE INDEX articles_source ON articles (source_id, published_at DESC);

CREATE TABLE fetch_log (
    id          INTEGER PRIMARY KEY,
    source_id   INTEGER NOT NULL REFERENCES sources (id),
    at          INTEGER NOT NULL,
    http_status INTEGER,
    items_new   INTEGER NOT NULL DEFAULT 0,
    error       TEXT
);

CREATE INDEX fetch_log_source_at ON fetch_log (source_id, at DESC);

INSERT INTO settings (key, value_json) VALUES
    ('user_agent',          '"news-reader/0.1 (+https://news.ytyz.ca)"'),
    ('max_backoff_minutes', '1440'),
    ('page_size',           '50');
