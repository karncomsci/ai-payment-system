-- Events, Jobs, and Audit Trail
-- T013: Inbox/outbox pattern with lease mechanism, session events, and audit logs

--------------------------------------------------------------------------------
-- LINE Inbox: Webhook events from LINE Platform
--------------------------------------------------------------------------------
CREATE TABLE line_inbox (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    destination text NOT NULL CHECK (btrim(destination) <> ''),
    webhook_event_id text NOT NULL CHECK (btrim(webhook_event_id) <> ''),
    payload jsonb NOT NULL CHECK (jsonb_typeof(payload) = 'object'),
    state text NOT NULL DEFAULT 'PENDING' 
        CHECK (state IN ('PENDING', 'PROCESSING', 'COMPLETED', 'FAILED')),
    lease_until timestamptz,
    attempts int NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    next_run_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (destination, webhook_event_id)
);

-- Index for job polling: find PENDING jobs ready to run
CREATE INDEX line_inbox_pending_jobs 
    ON line_inbox (state, next_run_at)
    WHERE state = 'PENDING';

-- Index for lease recovery: find PROCESSING jobs with expired lease
CREATE INDEX line_inbox_expired_lease
    ON line_inbox (state, lease_until)
    WHERE state = 'PROCESSING';

-- WARNING: payload field should NOT contain:
-- - User's LINE ID (use reference in related tables)
-- - Full message text with PII
-- - Internal tokens or secrets
-- Only store minimal webhook metadata necessary for idempotency and routing

--------------------------------------------------------------------------------
-- Outbox Jobs: Deferred tasks for external operations
--------------------------------------------------------------------------------
CREATE TABLE outbox_jobs (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    kind text NOT NULL CHECK (kind IN ('create_payment', 'delivery_message', 'paid_notification')),
    business_key text NOT NULL CHECK (btrim(business_key) <> ''),
    payload jsonb NOT NULL CHECK (jsonb_typeof(payload) = 'object'),
    state text NOT NULL DEFAULT 'PENDING'
        CHECK (state IN ('PENDING', 'PROCESSING', 'COMPLETED', 'FAILED')),
    lease_until timestamptz,
    attempts int NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    next_run_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (kind, business_key)
);

-- Index for job polling: find PENDING jobs ready to run
CREATE INDEX outbox_jobs_pending_jobs
    ON outbox_jobs (state, next_run_at)
    WHERE state = 'PENDING';

-- Index for lease recovery: find PROCESSING jobs with expired lease
CREATE INDEX outbox_jobs_expired_lease
    ON outbox_jobs (state, lease_until)
    WHERE state = 'PROCESSING';

-- Business key semantics per kind:
-- - create_payment: payment_intent.id
-- - delivery_message: LINE message correlation ID
-- - paid_notification: order.id

--------------------------------------------------------------------------------
-- Session Events: Server-sent events stream per session
--------------------------------------------------------------------------------
CREATE TABLE session_events (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    session_id uuid NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    kind text NOT NULL CHECK (btrim(kind) <> ''),
    sequence bigint NOT NULL CHECK (sequence >= 0),
    resource_ref text CHECK (resource_ref IS NULL OR btrim(resource_ref) <> ''),
    correlation_id uuid NOT NULL DEFAULT gen_random_uuid(),
    payload jsonb NOT NULL CHECK (jsonb_typeof(payload) = 'object'),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (session_id, sequence)
);

-- Index for SSE replay: get events after a sequence number
CREATE INDEX session_events_replay
    ON session_events (session_id, sequence, created_at);

-- Index for correlation: link events to audit logs
CREATE INDEX session_events_correlation
    ON session_events (correlation_id);

-- Event kinds follow SSE contract in channels.md:
-- - chat_delta, cart_updated, quote_ready, payment_created, 
--   payment_pending, payment_succeeded, order_confirmed, etc.

--------------------------------------------------------------------------------
-- Audit Logs: Immutable audit trail with redaction rules
--------------------------------------------------------------------------------
CREATE TABLE audit_logs (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    correlation_id uuid NOT NULL,
    actor_type text NOT NULL CHECK (actor_type IN ('USER', 'SYSTEM', 'WORKER')),
    actor_id text,
    action text NOT NULL CHECK (btrim(action) <> ''),
    resource_type text NOT NULL CHECK (btrim(resource_type) <> ''),
    resource_id text NOT NULL CHECK (btrim(resource_id) <> ''),
    details jsonb CHECK (details IS NULL OR jsonb_typeof(details) = 'object'),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP
);

-- Index for correlation: trace all actions in a workflow
CREATE INDEX audit_logs_correlation
    ON audit_logs (correlation_id);

-- Index for investigation: find actions by resource
CREATE INDEX audit_logs_resource
    ON audit_logs (resource_type, resource_id, created_at DESC);

-- Index for timeline: chronological audit trail
CREATE INDEX audit_logs_timeline
    ON audit_logs (created_at DESC);

-- SECURITY: details field MUST NOT contain:
-- - Secrets (API keys, tokens, passwords, signatures)
-- - Full addresses (use address_id reference only)
-- - Payment URLs or QR codes (use payment_intent.id reference)
-- - Credit card numbers or bank account details
-- - Full LINE user IDs (use hashed or truncated references)
--
-- Violation of these rules may expose PII/secrets in logs.
-- Use CHECK constraint or application-level validation.

COMMENT ON COLUMN audit_logs.details IS 
'JSON payload. MUST NOT contain: secrets, full addresses, payment URLs, credit card numbers, or full LINE user IDs. Use references only.';
