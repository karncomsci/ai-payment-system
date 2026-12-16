-- Independent simulator ledger. No foreign keys or writes to the commerce payment state.
CREATE TABLE mock_provider_payments (
    provider_ref uuid PRIMARY KEY,
    merchant_ref text NOT NULL UNIQUE CHECK (btrim(merchant_ref) <> ''),
    idempotency_key uuid NOT NULL UNIQUE,
    order_id uuid NOT NULL,
    amount_minor bigint NOT NULL CHECK (amount_minor >= 0),
    method text NOT NULL CHECK (method IN ('LINK', 'PROMPTPAY_QR')),
    checkout_url text CHECK (checkout_url LIKE 'https://%'),
    status text NOT NULL DEFAULT 'PENDING'
        CHECK (status IN ('PENDING', 'SUCCEEDED', 'FAILED', 'CANCELLED')),
    created_at timestamptz NOT NULL,
    expires_at timestamptz NOT NULL CHECK (expires_at > created_at),
    paid_at timestamptz,
    CHECK ((method = 'LINK') = (checkout_url IS NOT NULL)),
    CHECK ((status = 'SUCCEEDED') = (paid_at IS NOT NULL)),
    CHECK (paid_at >= created_at)
);
