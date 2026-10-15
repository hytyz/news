ALTER TABLE clusters ADD COLUMN importance_adj INTEGER;

INSERT INTO settings (key, value_json) VALUES
    ('importance_bias_points', '4'),
    ('long_form_penalty_max',  '0.3');
