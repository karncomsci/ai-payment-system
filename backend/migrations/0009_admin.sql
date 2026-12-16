CREATE TABLE admin_users (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    handle text NOT NULL UNIQUE CHECK (handle ~ '^[a-z0-9_-]{3,50}$'),
    role text NOT NULL CHECK (role IN ('OWNER', 'CATALOG', 'OPERATIONS', 'SUPPORT')),
    credential_hash bytea NOT NULL UNIQUE CHECK (octet_length(credential_hash) = 32),
    enabled boolean NOT NULL DEFAULT true
);

CREATE TABLE admin_sessions (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    admin_id uuid NOT NULL REFERENCES admin_users (id),
    token_hash bytea NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    created_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    expires_at timestamptz NOT NULL CHECK (expires_at > created_at)
);

CREATE INDEX admin_sessions_expiry ON admin_sessions (expires_at);

ALTER TABLE audit_logs
    DROP CONSTRAINT audit_logs_actor_type_check,
    ADD CONSTRAINT audit_logs_actor_type_check CHECK (actor_type IN ('USER', 'SYSTEM', 'WORKER', 'ADMIN'));

CREATE INDEX audit_logs_admin_timeline ON audit_logs (created_at DESC, id DESC)
    WHERE actor_type = 'ADMIN';
