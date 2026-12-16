ALTER TABLE carts
    ADD CONSTRAINT carts_session_key UNIQUE (id, session_id);

ALTER TABLE quotes
    ADD CONSTRAINT quotes_checkout_key UNIQUE (id, version, cart_id, cart_version, owner_id, channel),
    ADD CONSTRAINT quotes_amount_key UNIQUE (id, amount_minor, currency);

ALTER TABLE quote_items
    ADD CONSTRAINT quote_items_price_key UNIQUE (quote_id, variant_id, quantity, unit_price_minor);

CREATE TABLE orders (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    quote_id uuid NOT NULL UNIQUE,
    quote_version bigint NOT NULL,
    cart_id uuid NOT NULL,
    cart_version bigint NOT NULL,
    owner_id uuid NOT NULL,
    channel text NOT NULL,
    generation bigint NOT NULL DEFAULT 1 CHECK (generation > 0),
    status text NOT NULL DEFAULT 'PENDING_PAYMENT'
        CHECK (status IN ('PENDING_PAYMENT', 'PAID', 'CANCELLED', 'REVIEW_REQUIRED')),
    amount_minor bigint NOT NULL,
    currency text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (cart_id, cart_version),
    UNIQUE (id, quote_id),
    FOREIGN KEY (quote_id, quote_version, cart_id, cart_version, owner_id, channel)
        REFERENCES quotes (id, version, cart_id, cart_version, owner_id, channel),
    FOREIGN KEY (quote_id, amount_minor, currency) REFERENCES quotes (id, amount_minor, currency)
);

CREATE TABLE order_items (
    order_id uuid NOT NULL,
    quote_id uuid NOT NULL,
    variant_id uuid NOT NULL,
    quantity integer NOT NULL CHECK (quantity > 0),
    unit_price_minor bigint NOT NULL CHECK (unit_price_minor >= 0),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (order_id, variant_id),
    UNIQUE (order_id, variant_id, quantity),
    FOREIGN KEY (order_id, quote_id) REFERENCES orders (id, quote_id),
    FOREIGN KEY (quote_id, variant_id, quantity, unit_price_minor)
        REFERENCES quote_items (quote_id, variant_id, quantity, unit_price_minor)
);

CREATE TABLE confirmation_actions (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    action_hash bytea NOT NULL UNIQUE CHECK (octet_length(action_hash) = 32),
    session_id uuid NOT NULL,
    owner_id uuid NOT NULL,
    channel text NOT NULL,
    quote_id uuid NOT NULL,
    quote_version bigint NOT NULL,
    cart_id uuid NOT NULL,
    cart_version bigint NOT NULL,
    method text NOT NULL CHECK (method IN ('LINK', 'PROMPTPAY_QR')),
    purpose text NOT NULL CHECK (purpose IN ('CHECKOUT', 'METHOD_CHANGE')),
    generation bigint NOT NULL,
    order_id uuid,
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    expires_at timestamptz NOT NULL CHECK (expires_at > created_at),
    FOREIGN KEY (quote_id, quote_version, cart_id, cart_version, owner_id, channel)
        REFERENCES quotes (id, version, cart_id, cart_version, owner_id, channel),
    FOREIGN KEY (session_id, owner_id, channel) REFERENCES sessions (id, owner_id, channel),
    FOREIGN KEY (cart_id, session_id) REFERENCES carts (id, session_id),
    FOREIGN KEY (order_id, quote_id) REFERENCES orders (id, quote_id),
    CHECK (
        (purpose = 'CHECKOUT' AND generation = 1 AND order_id IS NULL)
        OR (purpose = 'METHOD_CHANGE' AND channel = 'WEB' AND generation > 1 AND order_id IS NOT NULL)
    )
);

CREATE FUNCTION check_confirmation_action_quote() RETURNS trigger
LANGUAGE plpgsql
AS $$
DECLARE
    snapshot quotes%ROWTYPE;
BEGIN
    SELECT * INTO snapshot FROM quotes WHERE id = NEW.quote_id;
    IF FOUND AND (
        NOT (NEW.method = ANY(snapshot.methods))
        OR (NEW.purpose = 'CHECKOUT' AND NEW.expires_at > snapshot.expires_at)
    ) THEN
        RAISE EXCEPTION 'Confirmation method or expiry does not match the quote'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER confirmation_actions_check_quote
    BEFORE INSERT ON confirmation_actions
    FOR EACH ROW EXECUTE FUNCTION check_confirmation_action_quote();

CREATE TABLE consents (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    confirmation_ref uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    action_id uuid NOT NULL UNIQUE REFERENCES confirmation_actions (id),
    order_id uuid NOT NULL,
    session_id uuid NOT NULL,
    owner_id uuid NOT NULL,
    channel text NOT NULL,
    quote_id uuid NOT NULL,
    quote_version bigint NOT NULL,
    generation bigint NOT NULL,
    purpose text NOT NULL,
    method text NOT NULL,
    amount_minor bigint NOT NULL,
    currency text NOT NULL,
    confirmed_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    expires_at timestamptz NOT NULL CHECK (confirmed_at < expires_at),
    UNIQUE (quote_id, generation),
    FOREIGN KEY (order_id, quote_id) REFERENCES orders (id, quote_id),
    FOREIGN KEY (quote_id, amount_minor, currency) REFERENCES quotes (id, amount_minor, currency)
);

CREATE FUNCTION check_consent_action() RETURNS trigger
LANGUAGE plpgsql
AS $$
DECLARE
    action confirmation_actions%ROWTYPE;
BEGIN
    SELECT * INTO action FROM confirmation_actions WHERE id = NEW.action_id;
    IF FOUND AND (
        ROW(NEW.session_id, NEW.owner_id, NEW.channel, NEW.quote_id, NEW.quote_version,
            NEW.generation, NEW.purpose, NEW.method, NEW.expires_at)
        IS DISTINCT FROM
        ROW(action.session_id, action.owner_id, action.channel, action.quote_id, action.quote_version,
            action.generation, action.purpose, action.method, action.expires_at)
        OR (action.order_id IS NOT NULL AND NEW.order_id <> action.order_id)
        OR NEW.confirmed_at < action.created_at
    ) THEN
        RAISE EXCEPTION 'Consent does not match its confirmation action'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER consents_check_action
    BEFORE INSERT ON consents
    FOR EACH ROW EXECUTE FUNCTION check_consent_action();

CREATE FUNCTION reject_checkout_snapshot_update() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION 'Checkout snapshots cannot be updated'
        USING ERRCODE = 'check_violation';
END;
$$;

CREATE TRIGGER confirmation_actions_snapshot_immutable
    BEFORE UPDATE ON confirmation_actions
    FOR EACH ROW EXECUTE FUNCTION reject_checkout_snapshot_update();

CREATE TRIGGER consents_snapshot_immutable
    BEFORE UPDATE ON consents
    FOR EACH ROW EXECUTE FUNCTION reject_checkout_snapshot_update();

CREATE TRIGGER order_items_snapshot_immutable
    BEFORE UPDATE ON order_items
    FOR EACH ROW EXECUTE FUNCTION reject_checkout_snapshot_update();

CREATE TABLE inventory_reservations (
    order_id uuid NOT NULL,
    variant_id uuid NOT NULL REFERENCES inventory (variant_id),
    qty integer NOT NULL CHECK (qty > 0),
    state text NOT NULL DEFAULT 'HELD' CHECK (state IN ('HELD', 'CONSUMED', 'RELEASED')),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    original_deadline timestamptz NOT NULL CHECK (original_deadline > created_at),
    hold_until timestamptz NOT NULL,
    extended_at timestamptz,
    PRIMARY KEY (order_id, variant_id),
    FOREIGN KEY (order_id, variant_id, qty) REFERENCES order_items (order_id, variant_id, quantity),
    CHECK (
        (extended_at IS NULL AND hold_until = original_deadline)
        OR (extended_at IS NOT NULL
            AND hold_until = original_deadline + interval '15 minutes'
            AND extended_at >= original_deadline AND extended_at < hold_until)
    )
);

CREATE INDEX inventory_reservations_held_deadline
    ON inventory_reservations (hold_until) WHERE state = 'HELD';

CREATE FUNCTION check_reservation_transition() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        IF NEW.state <> 'HELD' OR NEW.extended_at IS NOT NULL THEN
            RAISE EXCEPTION 'New reservations must start held without an extension'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN NEW;
    END IF;

    IF ROW(OLD.order_id, OLD.variant_id, OLD.qty, OLD.created_at, OLD.original_deadline)
        IS DISTINCT FROM ROW(NEW.order_id, NEW.variant_id, NEW.qty, NEW.created_at, NEW.original_deadline)
        OR (OLD.state <> 'HELD' AND NEW.state <> OLD.state)
        OR (OLD.extended_at IS NOT NULL AND NEW.extended_at IS DISTINCT FROM OLD.extended_at)
        OR (NEW.extended_at IS DISTINCT FROM OLD.extended_at
            AND (OLD.state <> 'HELD' OR NEW.state <> 'HELD'))
    THEN
        RAISE EXCEPTION 'Invalid reservation transition'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER inventory_reservations_check_transition
    BEFORE INSERT OR UPDATE ON inventory_reservations
    FOR EACH ROW EXECUTE FUNCTION check_reservation_transition();
