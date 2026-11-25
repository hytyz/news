INSERT INTO settings (key, value_json) VALUES
    ('model_prices', '{"@cf/baai/bge-m3":{"input":0.012,"output":0},"@cf/mistralai/mistral-small-3.1-24b-instruct":{"input":0.351,"output":0.555},"@cf/meta/llama-3.1-8b-instruct-fp8-fast":{"input":0.045,"output":0.384},"gemini-3.6-flash":{"input":0.75,"output":3.75}}'),
    ('plan_monthly',        '5'),
    ('budget_monthly',      '10'),
    ('strong_model_budget', '5');
