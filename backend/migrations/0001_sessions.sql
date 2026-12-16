CREATE TABLE sessions (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_id uuid NOT NULL,
    channel text NOT NULL CHECK (channel IN ('WEB', 'LINE')),
    cookie_hash bytea UNIQUE,
    line_destination text,
    line_user_id text,
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    expires_at timestamptz NOT NULL,
    CONSTRAINT sessions_expire_after_creation CHECK (expires_at > created_at),
    CONSTRAINT sessions_channel_binding CHECK (
        (channel = 'WEB'
            AND cookie_hash IS NOT NULL
            AND octet_length(cookie_hash) = 32
            AND line_destination IS NULL
            AND line_user_id IS NULL)
        OR
        (channel = 'LINE'
            AND cookie_hash IS NULL
            AND NULLIF(btrim(line_destination), '') IS NOT NULL
            AND NULLIF(btrim(line_user_id), '') IS NOT NULL)
    )
);

CREATE INDEX sessions_line_identity
    ON sessions (line_destination, line_user_id, expires_at DESC)
    WHERE channel = 'LINE';

CREATE TABLE chat_messages (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    session_id uuid NOT NULL REFERENCES sessions (id),
    client_message_id text NOT NULL CHECK (btrim(client_message_id) <> ''),
    role text NOT NULL CHECK (role IN ('USER', 'ASSISTANT')),
    body text NOT NULL CHECK (btrim(body) <> ''),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT chat_messages_session_client_message UNIQUE (session_id, client_message_id)
);

CREATE INDEX chat_messages_history
    ON chat_messages (session_id, created_at, id);
