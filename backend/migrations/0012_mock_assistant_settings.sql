CREATE TABLE mock_assistant_settings (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    version bigint NOT NULL CHECK (version > 0),
    provider_order text[] NOT NULL CHECK (
        cardinality(provider_order) = 3
        AND provider_order @> ARRAY['claude_code', 'codex', 'google_antigravity']
    ),
    automatic_fallback boolean NOT NULL
);
