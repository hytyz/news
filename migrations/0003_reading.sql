CREATE TABLE clusters (
    id           INTEGER PRIMARY KEY,
    first_seen   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL,
    category     TEXT,
    importance   INTEGER,
    headline     TEXT    NOT NULL,
    source_count INTEGER NOT NULL DEFAULT 1,
    status       TEXT    NOT NULL DEFAULT 'candidate'
                 CHECK (status IN ('candidate', 'on_page', 'read', 'saved', 'dismissed'))
);

CREATE INDEX clusters_status ON clusters (status, first_seen DESC);

CREATE TABLE reading (
    cluster_id        INTEGER PRIMARY KEY REFERENCES clusters (id),
    opened_at         INTEGER,
    dwell_ms          INTEGER,
    last_seen_version INTEGER,
    read_at           INTEGER,
    saved             INTEGER NOT NULL DEFAULT 0,
    saved_at          INTEGER
);

INSERT INTO clusters (id, first_seen, updated_at, headline, source_count)
SELECT id, published_at, fetched_at, title, 1 FROM articles WHERE cluster_id IS NULL;

UPDATE articles SET cluster_id = id WHERE cluster_id IS NULL;

CREATE INDEX articles_cluster ON articles (cluster_id);

CREATE VIRTUAL TABLE articles_fts USING fts5 (
    title, content_text, author,
    tokenize = 'unicode61 remove_diacritics 2'
);

INSERT INTO articles_fts (rowid, title, content_text, author)
SELECT a.id, a.title, COALESCE(a.content_text, ''), COALESCE(au.display_name, '')
FROM articles a LEFT JOIN authors au ON au.id = a.author_id;

CREATE TRIGGER articles_fts_insert AFTER INSERT ON articles BEGIN
    INSERT INTO articles_fts (rowid, title, content_text, author)
    VALUES (
        new.id, new.title, COALESCE(new.content_text, ''),
        COALESCE((SELECT display_name FROM authors WHERE id = new.author_id), '')
    );
END;

CREATE TRIGGER articles_fts_delete AFTER DELETE ON articles BEGIN
    DELETE FROM articles_fts WHERE rowid = old.id;
END;

CREATE TRIGGER articles_fts_update AFTER UPDATE OF title, content_text, author_id ON articles BEGIN
    DELETE FROM articles_fts WHERE rowid = old.id;
    INSERT INTO articles_fts (rowid, title, content_text, author)
    VALUES (
        new.id, new.title, COALESCE(new.content_text, ''),
        COALESCE((SELECT display_name FROM authors WHERE id = new.author_id), '')
    );
END;

INSERT INTO settings (key, value_json) VALUES
    ('image_max_bytes', '5000000');
