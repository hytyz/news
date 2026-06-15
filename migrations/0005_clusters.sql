ALTER TABLE articles ADD COLUMN embedding BLOB;
ALTER TABLE articles ADD COLUMN embedded_at INTEGER;

ALTER TABLE clusters ADD COLUMN centroid BLOB;
ALTER TABLE clusters ADD COLUMN member_count INTEGER NOT NULL DEFAULT 1;

CREATE INDEX articles_embed_queue ON articles (embedded_at, fetched_at);
CREATE INDEX clusters_updated ON clusters (updated_at);

INSERT INTO settings (key, value_json) VALUES
    ('embed_model',      '"@cf/baai/bge-m3"'),
    ('same_event_model', '"@cf/meta/llama-3.2-3b-instruct"'),
    ('embed_batch',      '50'),
    ('embed_max_chars',  '1600'),
    ('embed_wait_hours', '2');
