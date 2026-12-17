-- Payment Intents, Attempts, Events, and Settlements
-- T012: Payment subsystem tables with idempotency, deduplication, and state management

-- payment_intents: Intent to pay, created when user confirms checkout or changes payment method
CREATE TABLE payment_intents (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    consent_id uuid NOT NULL UNIQUE REFERENCES consents (id),
    order_id uuid NOT NULL,
    generation bigint NOT NULL CHECK (generation > 0),
    idempotency_key uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    method text NOT NULL CHECK (method IN ('LINK', 'PROMPTPAY_QR')),
    mode text NOT NULL CHECK (mode = 'mock'),
    merchant_ref text NOT NULL UNIQUE CHECK (btrim(merchant_ref) <> ''),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (order_id, generation),
    FOREIGN KEY (order_id) REFERENCES orders (id)
);

CREATE INDEX payment_intents_order_id ON payment_intents (order_id);

-- payment_attempts: Attempts to create payment artifact (link/QR), possibly with retries
CREATE TABLE payment_attempts (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    intent_id uuid NOT NULL REFERENCES payment_intents (id),
    order_id uuid NOT NULL REFERENCES orders (id),
    provider text NOT NULL CHECK (btrim(provider) <> ''),
    mode text NOT NULL CHECK (mode = 'mock'),
    provider_ref text CHECK (btrim(provider_ref) <> ''),
    status text NOT NULL DEFAULT 'CREATED'
        CHECK (status IN ('CREATED', 'PENDING', 'SUCCEEDED', 'FAILED', 'EXPIRED', 'CANCELLED', 'UNKNOWN', 'REVIEW_REQUIRED')),
    verified_at timestamptz CHECK (verified_at >= created_at),
    artifact jsonb CHECK (artifact IS NULL OR jsonb_typeof(artifact) = 'object'),
    expiry timestamptz CHECK (expiry IS NULL OR expiry > created_at),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (provider, mode, provider_ref)
);

CREATE INDEX payment_attempts_intent_id ON payment_attempts (intent_id);
CREATE INDEX payment_attempts_order_id ON payment_attempts (order_id);

-- Conditional unique index: only one active attempt per order
-- Active = status in (CREATED, PENDING, UNKNOWN, REVIEW_REQUIRED)
CREATE UNIQUE INDEX payment_attempts_one_active_per_order
    ON payment_attempts (order_id)
    WHERE status IN ('CREATED', 'PENDING', 'UNKNOWN', 'REVIEW_REQUIRED');

-- Constraint: attempt must reference the same order as its intent
CREATE FUNCTION check_payment_attempt_order() RETURNS trigger
LANGUAGE plpgsql
AS $$
DECLARE
    intent_order_id uuid;
BEGIN
    SELECT order_id INTO intent_order_id FROM payment_intents WHERE id = NEW.intent_id;
    IF FOUND AND intent_order_id <> NEW.order_id THEN
        RAISE EXCEPTION 'Payment attempt order_id must match intent order_id'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER payment_attempts_check_order
    BEFORE INSERT OR UPDATE ON payment_attempts
    FOR EACH ROW EXECUTE FUNCTION check_payment_attempt_order();

-- payment_events: Webhook events or inquiry responses from payment providers
CREATE TABLE payment_events (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    provider text NOT NULL CHECK (btrim(provider) <> ''),
    mode text NOT NULL CHECK (mode = 'mock'),
    event_key text NOT NULL CHECK (btrim(event_key) <> ''),
    payload jsonb NOT NULL CHECK (jsonb_typeof(payload) = 'object'),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (provider, mode, event_key)
);

CREATE INDEX payment_events_created_at ON payment_events (created_at);

-- settlements: Final settlement record per order
CREATE TABLE settlements (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    order_id uuid NOT NULL UNIQUE REFERENCES orders (id),
    provider text NOT NULL CHECK (btrim(provider) <> ''),
    mode text NOT NULL CHECK (mode = 'mock'),
    provider_ref text NOT NULL CHECK (btrim(provider_ref) <> ''),
    settled_at timestamptz NOT NULL,
    amount_minor bigint NOT NULL CHECK (amount_minor >= 0),
    currency text NOT NULL CHECK (currency = 'THB'),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (provider, mode, provider_ref)
);

CREATE INDEX settlements_order_id ON settlements (order_id);
CREATE INDEX settlements_settled_at ON settlements (settled_at);
