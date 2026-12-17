ALTER TABLE mock_assistant_settings
    ADD COLUMN provider_models jsonb NOT NULL DEFAULT
        '{"claude_code":"sonnet","codex":"gpt-5-codex","google_antigravity":"gemini-2.5-pro"}'::jsonb
    CHECK (
        jsonb_typeof(provider_models) = 'object'
        AND provider_models ?& ARRAY['claude_code', 'codex', 'google_antigravity']
        AND provider_models - ARRAY['claude_code', 'codex', 'google_antigravity'] = '{}'::jsonb
        AND jsonb_typeof(provider_models->'claude_code') = 'string'
        AND jsonb_typeof(provider_models->'codex') = 'string'
        AND jsonb_typeof(provider_models->'google_antigravity') = 'string'
    );
