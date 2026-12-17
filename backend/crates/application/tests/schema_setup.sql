-- Schema setup for integration tests (T014)
-- This file documents the minimal schema required for checkout tests
-- In practice, use the actual migration files from backend/migrations/

-- Sessions table (from 0001_sessions.sql)
CREATE TABLE IF NOT EXISTS sessions (
    id UUID PRIMARY KEY,
    channel TEXT NOT NULL CHECK (channel IN ('WEB', 'LINE')),
    owner UUID NOT NULL,
    destination TEXT,
    "userId" TEXT,
    expires_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT line_destination_check CHECK (
        (channel = 'LINE' AND destination IS NOT NULL AND "userId" IS NOT NULL)
        OR (channel = 'WEB' AND destination IS NULL AND "userId" IS NULL)
    )
);

CREATE INDEX IF NOT EXISTS idx_sessions_owner ON sessions(owner);
CREATE INDEX IF NOT EXISTS idx_sessions_destination_userId ON sessions(destination, "userId") 
    WHERE channel = 'LINE';

-- Chat messages table
CREATE TABLE IF NOT EXISTS chat_messages (
    id UUID PRIMARY KEY,
    session UUID NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    client_message_id TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (session, client_message_id)
);

-- Variants table (from 0002_catalog.sql)
CREATE TABLE IF NOT EXISTS variants (
    id UUID PRIMARY KEY,
    sku TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    price_minor BIGINT NOT NULL CHECK (price_minor >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- Inventory table
CREATE TABLE IF NOT EXISTS inventory (
    variant UUID PRIMARY KEY REFERENCES variants(id),
    available INTEGER NOT NULL CHECK (available >= 0),
    reserved INTEGER NOT NULL CHECK (reserved >= 0),
    sold INTEGER NOT NULL CHECK (sold >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- Carts table
CREATE TABLE IF NOT EXISTS carts (
    id UUID PRIMARY KEY,
    owner UUID NOT NULL,
    channel TEXT NOT NULL CHECK (channel IN ('WEB', 'LINE')),
    version INTEGER NOT NULL CHECK (version > 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_carts_owner ON carts(owner);

-- Cart items table
CREATE TABLE IF NOT EXISTS cart_items (
    cart UUID NOT NULL REFERENCES carts(id) ON DELETE CASCADE,
    variant UUID NOT NULL REFERENCES variants(id),
    quantity INTEGER NOT NULL CHECK (quantity > 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (cart, variant)
);

-- Addresses table
CREATE TABLE IF NOT EXISTS addresses (
    id UUID PRIMARY KEY,
    owner UUID NOT NULL,
    cart UUID NOT NULL REFERENCES carts(id),
    service_area TEXT NOT NULL,
    version INTEGER NOT NULL CHECK (version > 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- Quotes table
CREATE TABLE IF NOT EXISTS quotes (
    id UUID PRIMARY KEY,
    cart UUID NOT NULL REFERENCES carts(id),
    cart_version INTEGER NOT NULL CHECK (cart_version > 0),
    owner UUID NOT NULL,
    channel TEXT NOT NULL CHECK (channel IN ('WEB', 'LINE')),
    version INTEGER NOT NULL CHECK (version > 0),
    address_ref UUID NOT NULL REFERENCES addresses(id),
    address_version INTEGER NOT NULL CHECK (address_version > 0),
    shipping_option TEXT NOT NULL,
    rule_version INTEGER NOT NULL CHECK (rule_version > 0),
    subtotal_minor BIGINT NOT NULL CHECK (subtotal_minor >= 0),
    discount_minor BIGINT NOT NULL CHECK (discount_minor >= 0),
    shipping_minor BIGINT NOT NULL CHECK (shipping_minor >= 0),
    tax_minor BIGINT NOT NULL CHECK (tax_minor >= 0),
    amount_minor BIGINT NOT NULL CHECK (amount_minor >= 0),
    currency TEXT NOT NULL DEFAULT 'THB',
    tax_policy TEXT NOT NULL,
    methods JSONB NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    status TEXT NOT NULL DEFAULT 'QUOTED' CHECK (status IN ('QUOTED', 'CONFIRMED', 'EXPIRED')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_quotes_owner ON quotes(owner);
CREATE INDEX IF NOT EXISTS idx_quotes_cart ON quotes(cart, cart_version);

-- Quote items table
CREATE TABLE IF NOT EXISTS quote_items (
    quote UUID NOT NULL REFERENCES quotes(id) ON DELETE CASCADE,
    variant UUID NOT NULL REFERENCES variants(id),
    quantity INTEGER NOT NULL CHECK (quantity > 0),
    unit_price_minor BIGINT NOT NULL CHECK (unit_price_minor >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (quote, variant)
);

-- Confirmation actions table (from 0003_checkout.sql)
CREATE TABLE IF NOT EXISTS confirmation_actions (
    action_hash TEXT PRIMARY KEY,
    session UUID NOT NULL REFERENCES sessions(id),
    owner UUID NOT NULL,
    channel TEXT NOT NULL CHECK (channel IN ('WEB', 'LINE')),
    quote UUID NOT NULL REFERENCES quotes(id),
    version INTEGER NOT NULL CHECK (version > 0),
    method TEXT NOT NULL CHECK (method IN ('LINK', 'PROMPTPAY_QR')),
    purpose TEXT NOT NULL CHECK (purpose IN ('INITIAL_PURCHASE', 'METHOD_CHANGE')),
    generation INTEGER NOT NULL CHECK (generation > 0),
    expiry TIMESTAMPTZ NOT NULL,
    order_id UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- Consents table
CREATE TABLE IF NOT EXISTS consents (
    id UUID PRIMARY KEY,
    session UUID NOT NULL REFERENCES sessions(id),
    owner UUID NOT NULL,
    channel TEXT NOT NULL CHECK (channel IN ('WEB', 'LINE')),
    quote UUID NOT NULL REFERENCES quotes(id),
    version INTEGER NOT NULL CHECK (version > 0),
    method TEXT NOT NULL CHECK (method IN ('LINK', 'PROMPTPAY_QR')),
    purpose TEXT NOT NULL CHECK (purpose IN ('INITIAL_PURCHASE', 'METHOD_CHANGE')),
    generation INTEGER NOT NULL CHECK (generation > 0),
    order_id UUID,
    confirmation_ref TEXT NOT NULL UNIQUE,
    confirmed_at TIMESTAMPTZ NOT NULL,
    amount_minor BIGINT NOT NULL CHECK (amount_minor >= 0),
    currency TEXT NOT NULL DEFAULT 'THB',
    expiry TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (quote, generation)
);

CREATE INDEX IF NOT EXISTS idx_consents_order ON consents(order_id);

-- Orders table
CREATE TABLE IF NOT EXISTS orders (
    id UUID PRIMARY KEY,
    quote_id UUID NOT NULL UNIQUE REFERENCES quotes(id),
    cart_id UUID NOT NULL,
    cart_version INTEGER NOT NULL CHECK (cart_version > 0),
    generation INTEGER NOT NULL CHECK (generation > 0),
    status TEXT NOT NULL DEFAULT 'PENDING_PAYMENT' 
        CHECK (status IN ('PENDING_PAYMENT', 'PAID', 'CANCELLED', 'REVIEW_REQUIRED')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (cart_id, cart_version)
);

CREATE INDEX IF NOT EXISTS idx_orders_status ON orders(status);

-- Inventory reservations table
CREATE TABLE IF NOT EXISTS inventory_reservations (
    id UUID PRIMARY KEY,
    order_id UUID NOT NULL REFERENCES orders(id),
    variant UUID NOT NULL REFERENCES variants(id),
    qty INTEGER NOT NULL CHECK (qty > 0),
    state TEXT NOT NULL CHECK (state IN ('HELD', 'CONSUMED', 'RELEASED')),
    original_deadline TIMESTAMPTZ NOT NULL,
    hold_until TIMESTAMPTZ NOT NULL,
    extended_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (order_id, variant)
);

CREATE INDEX IF NOT EXISTS idx_reservations_state ON inventory_reservations(state);

-- Payment intents table (from 0004_payment.sql)
CREATE TABLE IF NOT EXISTS payment_intents (
    id UUID PRIMARY KEY,
    consent_id UUID NOT NULL UNIQUE REFERENCES consents(id),
    order_id UUID NOT NULL,
    generation INTEGER NOT NULL CHECK (generation > 0),
    idempotency_key TEXT NOT NULL UNIQUE,
    method TEXT NOT NULL CHECK (method IN ('LINK', 'PROMPTPAY_QR')),
    mode TEXT NOT NULL CHECK (mode IN ('mock', 'live')),
    merchant_ref TEXT NOT NULL UNIQUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (order_id, generation)
);

CREATE INDEX IF NOT EXISTS idx_payment_intents_order ON payment_intents(order_id);

-- Payment attempts table
CREATE TABLE IF NOT EXISTS payment_attempts (
    id UUID PRIMARY KEY,
    intent UUID NOT NULL REFERENCES payment_intents(id),
    order_id UUID NOT NULL REFERENCES orders(id),
    provider TEXT NOT NULL,
    mode TEXT NOT NULL CHECK (mode IN ('mock', 'live')),
    provider_ref TEXT,
    status TEXT NOT NULL CHECK (status IN ('CREATED', 'PENDING', 'SUCCEEDED', 'FAILED', 'EXPIRED', 'CANCELLED', 'UNKNOWN', 'REVIEW_REQUIRED')),
    verified_at TIMESTAMPTZ,
    artifact JSONB,
    expiry TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_payment_attempts_order ON payment_attempts(order_id);
CREATE UNIQUE INDEX IF NOT EXISTS idx_payment_attempts_provider_ref 
    ON payment_attempts(provider, mode, provider_ref) 
    WHERE provider_ref IS NOT NULL;

-- Outbox jobs table (from 0005_events.sql)
CREATE TABLE IF NOT EXISTS outbox_jobs (
    id UUID PRIMARY KEY,
    kind TEXT NOT NULL,
    business_key TEXT NOT NULL,
    payload JSONB NOT NULL,
    state TEXT NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'running', 'completed', 'failed')),
    attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    lease_until TIMESTAMPTZ,
    next_run_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (kind, business_key)
);

CREATE INDEX IF NOT EXISTS idx_outbox_jobs_state ON outbox_jobs(state, next_run_at)
    WHERE state IN ('pending', 'running');

-- Payment events table
CREATE TABLE IF NOT EXISTS payment_events (
    id UUID PRIMARY KEY,
    provider TEXT NOT NULL,
    mode TEXT NOT NULL CHECK (mode IN ('mock', 'live')),
    event_key TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (provider, mode, event_key)
);

-- Settlements table
CREATE TABLE IF NOT EXISTS settlements (
    id UUID PRIMARY KEY,
    order_id UUID NOT NULL UNIQUE REFERENCES orders(id),
    provider TEXT NOT NULL,
    mode TEXT NOT NULL CHECK (mode IN ('mock', 'live')),
    provider_ref TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (provider, mode, provider_ref)
);
