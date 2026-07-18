CREATE TABLE categories (
    slug        TEXT PRIMARY KEY,
    name        TEXT    NOT NULL,
    description TEXT    NOT NULL,
    gate        INTEGER NOT NULL,
    followed    INTEGER NOT NULL DEFAULT 1,
    position    INTEGER NOT NULL
);

INSERT INTO categories (slug, name, description, gate, position) VALUES
    ('cybersecurity', 'cybersecurity', 'Critical-severity and actively exploited vulnerabilities, major breaches, nation-state campaigns', 7, 1),
    ('semiconductors', 'semiconductors', 'Export controls, tariffs, fab breakthroughs, supply-chain shocks', 8, 2),
    ('cs_languages', 'cs & languages', 'Releases of Haskell, OCaml, Scala, F#, Elixir, Rust, Python; significant PL research; major industry news', 6, 3),
    ('os_distributed', 'os & distributed systems', 'Kernel and OS developments, consensus, databases, large outages and their postmortems', 6, 4),
    ('embedded', 'embedded & firmware', 'Microcontrollers, RISC-V, Zephyr and embedded OSes, firmware security, toolchains', 5, 5),
    ('ee', 'ee industry & culture', 'Stories an electrical engineer would discuss with colleagues: teardowns, design failures and post-mortems, power grid events, component shortages, notable launches, test equipment, licensing and careers, hobbyist builds, community controversies; nothing tutorial', 5, 6),
    ('math', 'math', 'Major results, proofs, prizes', 7, 7),
    ('health', 'health', 'Major trials, approvals, outbreaks, guidance changes', 7, 8),
    ('science', 'science (other)', 'Only landmark results', 9, 9),
    ('canada_bc', 'canada & bc politics', 'Federal, BC and Metro Vancouver decisions that affect people aged 20-40: housing, transit, cost of living, tax, education, labour', 6, 10),
    ('us_politics', 'us politics', 'High-level federal actions, Supreme Court, elections', 7, 11),
    ('geopolitics', 'geopolitics', 'Russia, China, Iran, Israel-Palestine, Kazakhstan, Europe: major developments only', 8, 12),
    ('law', 'law', 'New precedents, notable lawsuits, unusual cases, top-court appointments; Canada federal and BC tribunals, US federal', 6, 13),
    ('economy', 'economy & markets', 'BoC and Fed rate decisions, CPI and jobs reports for Canada and the US, large market moves', 7, 14),
    ('f1', 'f1 & f1 academy', 'Results, technical analysis, driver market, controversies', 5, 15),
    ('games', 'games', 'Path of Exile, Path of Exile 2 and World of Warcraft (all versions; WoW Forever followed for its overall direction, not routine content updates; retail expansions rank equally with it): league and expansion announcements, datamined and leaked content, studio business news (Grinding Gear Games, Tencent, Blizzard, Microsoft), launch-week outages, queues, rollbacks and economy-breaking exploits. Patch notes only as reports on their noteworthy changes. No esports', 6, 16);

CREATE TABLE profiles (
    category   TEXT    NOT NULL REFERENCES categories (slug),
    kind       TEXT    NOT NULL CHECK (kind IN ('liked', 'disliked')),
    vector     BLOB    NOT NULL,
    ratings    INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (category, kind)
);

CREATE TABLE weights (
    entity_type TEXT    NOT NULL CHECK (entity_type IN ('topic', 'source', 'author', 'category')),
    entity_id   TEXT    NOT NULL,
    weight      REAL    NOT NULL DEFAULT 0,
    n_obs       INTEGER NOT NULL DEFAULT 0,
    updated_at  INTEGER NOT NULL,
    PRIMARY KEY (entity_type, entity_id)
);

CREATE TABLE slots (
    lane       TEXT    NOT NULL DEFAULT 'main' CHECK (lane IN ('main', 'urgent')),
    slot_no    INTEGER NOT NULL,
    cluster_id INTEGER NOT NULL REFERENCES clusters (id),
    placed_at  INTEGER NOT NULL,
    score_json TEXT    NOT NULL,
    PRIMARY KEY (lane, slot_no)
);

CREATE TABLE labels (
    article_id   INTEGER PRIMARY KEY,
    category     TEXT,
    importance   INTEGER,
    content_type TEXT,
    labelled_at  INTEGER NOT NULL
);

ALTER TABLE articles ADD COLUMN prefilter_pass INTEGER;
ALTER TABLE articles ADD COLUMN classified_at INTEGER;
ALTER TABLE articles ADD COLUMN classify_error TEXT;

ALTER TABLE clusters ADD COLUMN subtopic TEXT;
ALTER TABLE clusters ADD COLUMN content_types TEXT;
ALTER TABLE clusters ADD COLUMN score REAL;
ALTER TABLE clusters ADD COLUMN score_json TEXT;
ALTER TABLE clusters ADD COLUMN scored_at INTEGER;

CREATE INDEX articles_classify_queue ON articles (prefilter_pass, classified_at);

INSERT INTO settings (key, value_json) VALUES
    ('classify_model',      '"@cf/meta/llama-3.1-8b-instruct-fp8-fast"'),
    ('classify_batch',      '5'),
    ('prefilter_floor',     '0.45'),
    ('interest_floor',      '0.40'),
    ('interest_ceiling',    '0.70'),
    ('slot_replace_margin', '0.15'),
    ('global_floor',        '0.25');
