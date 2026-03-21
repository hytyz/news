CREATE TABLE settings (
    key        TEXT PRIMARY KEY,
    value_json TEXT NOT NULL
);

INSERT INTO settings (key, value_json) VALUES
    ('third_slot_importance',      '9'),
    ('updated_boost',              '0.1'),
    ('urgent_min_importance',      '9'),
    ('urgent_min_major_outlets',   '3'),
    ('urgent_max_per_day',         '2'),
    ('alert_min_importance',       '10'),
    ('alert_min_major_outlets',    '5'),
    ('alert_window_hours',         '2'),
    ('alert_max_per_24h',          '1'),
    ('score_weights', '{"interest":0.35,"importance":0.20,"topic":0.15,"source":0.10,"author":0.05,"coverage":0.10,"primary":0.05}'),
    ('recency_half_life_hours',    '{"news":18,"analysis":168}'),
    ('all_blocked_penalty',        '0.3'),
    ('favourite_author_bonus',     '0.3'),
    ('learning_rate',              '0.3'),
    ('implicit_rate_divisor',      '3'),
    ('quick_exit_ms',              '10000'),
    ('cluster_join_similarity',    '0.85'),
    ('cluster_new_similarity',     '0.78'),
    ('cluster_window_hours',       '72'),
    ('excerpt_max_chars',          '600'),
    ('synth_sources',              '5'),
    ('synth_tokens_per_source',    '800'),
    ('paywall_wait_hours',         '6'),
    ('retention_days',             '90'),
    ('fetch_log_days',             '14');
