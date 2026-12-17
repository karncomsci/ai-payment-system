CREATE TABLE handoff_tickets (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    session_id uuid NOT NULL REFERENCES sessions (id),
    order_id uuid REFERENCES orders (id),
    reason text NOT NULL CHECK (reason IN ('CUSTOMER_REQUEST', 'UNRESOLVED_QUESTION', 'PAYMENT_REVIEW')),
    state text NOT NULL DEFAULT 'OPEN' CHECK (state IN ('OPEN', 'ASSIGNED', 'CLOSED')),
    assigned_admin_id uuid REFERENCES admin_users (id),
    response text CHECK (char_length(response) BETWEEN 1 AND 500),
    created_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    updated_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    CHECK ((reason = 'PAYMENT_REVIEW') = (order_id IS NOT NULL)),
    CHECK ((state = 'OPEN') = (assigned_admin_id IS NULL)),
    CHECK ((state = 'CLOSED') = (response IS NOT NULL))
);

CREATE UNIQUE INDEX handoff_active_session ON handoff_tickets (session_id)
    WHERE order_id IS NULL AND state <> 'CLOSED';
CREATE UNIQUE INDEX handoff_active_order ON handoff_tickets (order_id)
    WHERE order_id IS NOT NULL AND state <> 'CLOSED';
CREATE INDEX handoff_session_history ON handoff_tickets (session_id, created_at DESC);
CREATE INDEX handoff_staff_queue ON handoff_tickets (state, updated_at DESC);

-- Open the staff ticket in the same transaction as the order's review state.
CREATE FUNCTION enqueue_web_payment_handoff() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO handoff_tickets (session_id, order_id, reason)
    SELECT session_id, NEW.id, 'PAYMENT_REVIEW' FROM carts WHERE id = NEW.cart_id
    ON CONFLICT DO NOTHING;
    RETURN NEW;
END;
$$;

CREATE TRIGGER web_payment_handoff
    AFTER UPDATE OF status ON orders FOR EACH ROW
    WHEN (NEW.channel = 'WEB' AND NEW.status = 'REVIEW_REQUIRED' AND OLD.status <> NEW.status)
    EXECUTE FUNCTION enqueue_web_payment_handoff();

INSERT INTO handoff_tickets (session_id, order_id, reason)
SELECT c.session_id, o.id, 'PAYMENT_REVIEW'
FROM orders o JOIN carts c ON c.id = o.cart_id
WHERE o.channel = 'WEB' AND o.status = 'REVIEW_REQUIRED';
