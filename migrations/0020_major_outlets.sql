ALTER TABLE sources ADD COLUMN major INTEGER NOT NULL DEFAULT 0;

UPDATE sources SET major = 1
WHERE url IN ('https://feeds.bbci.co.uk/news/world/rss.xml', 'https://feeds.npr.org/1014/rss.xml');

INSERT OR IGNORE INTO sources
    (name, url, kind, language, country, category_hint, fetch_interval_min,
     state_media, state_aligned, paywalled, primary_source, opinion_default, always_classify, major)
VALUES
    ('CBC Top Stories',    'https://www.cbc.ca/cmlink/rss-topstories',                    'rss', 'en', 'CA', NULL, 15, 0, 0, 0, 0, 0, 1, 1),
    ('The Guardian World', 'https://www.theguardian.com/world/rss',                       'rss', 'en', 'GB', NULL, 15, 0, 0, 0, 0, 0, 1, 1),
    ('Al Jazeera English', 'https://www.aljazeera.com/xml/rss/all.xml',                   'rss', 'en', 'QA', NULL, 15, 0, 0, 0, 0, 0, 1, 1),
    ('DW',                 'https://rss.dw.com/rdf/rss-en-top',                           'rss', 'en', 'DE', NULL, 15, 0, 0, 0, 0, 0, 1, 1),
    ('France 24',          'https://www.france24.com/en/rss',                             'rss', 'en', 'FR', NULL, 15, 0, 0, 0, 0, 0, 1, 1),
    ('NYT World',          'https://rss.nytimes.com/services/xml/rss/nyt/World.xml',      'rss', 'en', 'US', NULL, 15, 0, 0, 1, 0, 0, 1, 1);
