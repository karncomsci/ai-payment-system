-- Website payment method change requests (E17–E19, T035).
-- One cancellation request per (order, generation); the previous attempt artifact
-- stays hidden (`GET payment` returns 409 while CANCELLING) until changeStatus resolves.

CREATE TABLE method_change_requests (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    order_id uuid NOT NULL REFERENCES orders (id),
    generation bigint NOT NULL CHECK (generation > 0),
    from_attempt_id uuid NOT NULL REFERENCES payment_attempts (id),
    to_method text NOT NULL CHECK (to_method IN ('LINK', 'PROMPTPAY_QR')),
    state text NOT NULL CHECK (state IN ('CANCELLING', 'AWAITING_CONFIRMATION', 'BLOCKED')),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    resolved_at timestamptz,
    UNIQUE (order_id, generation)
);

CREATE INDEX method_change_requests_cancelling
    ON method_change_requests (order_id, generation)
    WHERE state = 'CANCELLING';
