\set ON_ERROR_STOP on

BEGIN;

DO $$
DECLARE
    buyer uuid := gen_random_uuid();
    shop_session uuid;
    cart uuid;
    address uuid;
    variant uuid;
    first_quote uuid;
    other_quote uuid;
    new_order uuid;
    initial_action uuid;
    replay_action uuid;
    change_action uuid;
    first_consent uuid;
    replay_consent uuid;
    action_deadline timestamptz := CURRENT_TIMESTAMP + interval '10 minutes';
    reservation_deadline timestamptz := CURRENT_TIMESTAMP + interval '15 minutes';
BEGIN
    SELECT id INTO STRICT variant FROM variants WHERE sku = 'tee-black-m';

    INSERT INTO sessions (owner_id, channel, cookie_hash, expires_at)
    VALUES (buyer, 'WEB', sha256(convert_to('checkout-test-cookie', 'UTF8')), CURRENT_TIMESTAMP + interval '1 hour')
    RETURNING id INTO shop_session;

    INSERT INTO carts (session_id, owner_id, channel) VALUES (shop_session, buyer, 'WEB')
    RETURNING id INTO cart;

    INSERT INTO addresses (cart_id, owner_id, recipient, phone, address_line, postal_code, service_area)
    VALUES (cart, buyer, 'Fixture recipient', 'fixture', 'Fixture address', '10110', 'bangkok')
    RETURNING id INTO address;

    INSERT INTO quotes (
        cart_id, cart_version, owner_id, channel, version, address_ref, address_version,
        shipping_option, rule_version, tax_policy, subtotal_minor, discount_minor,
        shipping_minor, tax_minor, amount_minor, methods, expires_at
    )
    VALUES
        (cart, 1, buyer, 'WEB', 1, address, 1, 'STANDARD', 1, 'INCLUSIVE',
            20000, 2000, 3500, 1407, 21500, ARRAY['LINK', 'PROMPTPAY_QR'], action_deadline),
        (cart, 1, buyer, 'WEB', 2, address, 1, 'STANDARD', 1, 'INCLUSIVE',
            20000, 2000, 3500, 1407, 21500, ARRAY['LINK'], action_deadline);

    SELECT id INTO STRICT first_quote FROM quotes WHERE cart_id = cart AND version = 1;
    SELECT id INTO STRICT other_quote FROM quotes WHERE cart_id = cart AND version = 2;
    INSERT INTO quote_items (quote_id, variant_id, quantity, unit_price_minor)
    VALUES (first_quote, variant, 2, 10000), (other_quote, variant, 2, 10000);

    INSERT INTO confirmation_actions (
        action_hash, session_id, owner_id, channel, quote_id, quote_version, cart_id,
        cart_version, method, purpose, generation, expires_at
    ) VALUES (
        sha256(convert_to('fixture-initial-action', 'UTF8')), shop_session, buyer, 'WEB',
        first_quote, 1, cart, 1, 'LINK', 'CHECKOUT', 1, action_deadline
    ) RETURNING id INTO initial_action;

    BEGIN
        INSERT INTO confirmation_actions (
            action_hash, session_id, owner_id, channel, quote_id, quote_version, cart_id,
            cart_version, method, purpose, generation, expires_at
        ) VALUES (
            sha256(convert_to('fixture-wrong-method', 'UTF8')), shop_session, buyer, 'WEB',
            other_quote, 2, cart, 1, 'PROMPTPAY_QR', 'CHECKOUT', 1, action_deadline
        );
        RAISE EXCEPTION 'Confirmation method was not offered by the quote';
    EXCEPTION WHEN check_violation THEN
        NULL;
    END;

    INSERT INTO orders (quote_id, quote_version, cart_id, cart_version, owner_id, channel, amount_minor, currency)
    VALUES (first_quote, 1, cart, 1, buyer, 'WEB', 21500, 'THB')
    RETURNING id INTO new_order;

    INSERT INTO order_items (order_id, quote_id, variant_id, quantity, unit_price_minor)
    VALUES (new_order, first_quote, variant, 2, 10000);

    BEGIN
        INSERT INTO consents (
            action_id, order_id, session_id, owner_id, channel, quote_id, quote_version,
            generation, purpose, method, amount_minor, currency, expires_at
        ) VALUES (
            initial_action, new_order, shop_session, buyer, 'WEB', first_quote, 1,
            1, 'CHECKOUT', 'PROMPTPAY_QR', 21500, 'THB', action_deadline
        );
        RAISE EXCEPTION 'Consent accepted a different payment method from the action';
    EXCEPTION WHEN check_violation THEN
        NULL;
    END;

    BEGIN
        INSERT INTO consents (
            action_id, order_id, session_id, owner_id, channel, quote_id, quote_version,
            generation, purpose, method, amount_minor, currency, confirmed_at, expires_at
        ) VALUES (
            initial_action, new_order, shop_session, buyer, 'WEB', first_quote, 1,
            1, 'CHECKOUT', 'LINK', 21500, 'THB', action_deadline, action_deadline
        );
        RAISE EXCEPTION 'Expired confirmation action was accepted';
    EXCEPTION WHEN check_violation THEN
        NULL;
    END;

    BEGIN
        INSERT INTO consents (
            action_id, order_id, session_id, owner_id, channel, quote_id, quote_version,
            generation, purpose, method, amount_minor, currency, expires_at
        ) VALUES (
            initial_action, new_order, shop_session, buyer, 'WEB', first_quote, 1,
            1, 'CHECKOUT', 'LINK', 21501, 'THB', action_deadline
        );
        RAISE EXCEPTION 'Consent accepted a different amount from the quote';
    EXCEPTION WHEN foreign_key_violation THEN
        NULL;
    END;

    INSERT INTO consents (
        action_id, order_id, session_id, owner_id, channel, quote_id, quote_version,
        generation, purpose, method, amount_minor, currency, expires_at
    ) VALUES (
        initial_action, new_order, shop_session, buyer, 'WEB', first_quote, 1,
        1, 'CHECKOUT', 'LINK', 21500, 'THB', action_deadline
    ) RETURNING id INTO first_consent;

    INSERT INTO inventory_reservations (order_id, variant_id, qty, original_deadline, hold_until)
    VALUES (new_order, variant, 2, reservation_deadline, reservation_deadline);

    INSERT INTO confirmation_actions (
        action_hash, session_id, owner_id, channel, quote_id, quote_version, cart_id,
        cart_version, method, purpose, generation, expires_at
    ) VALUES (
        sha256(convert_to('fixture-retry-action', 'UTF8')), shop_session, buyer, 'WEB',
        first_quote, 1, cart, 1, 'LINK', 'CHECKOUT', 1, action_deadline
    ) RETURNING id INTO replay_action;

    INSERT INTO consents (
        action_id, order_id, session_id, owner_id, channel, quote_id, quote_version,
        generation, purpose, method, amount_minor, currency, expires_at
    ) VALUES (
        replay_action, new_order, shop_session, buyer, 'WEB', first_quote, 1,
        1, 'CHECKOUT', 'LINK', 21500, 'THB', action_deadline
    ) ON CONFLICT (quote_id, generation) DO NOTHING
    RETURNING id INTO replay_consent;

    IF replay_consent IS NOT NULL OR (SELECT id FROM consents WHERE quote_id = first_quote AND generation = 1)
        IS DISTINCT FROM first_consent
    THEN
        RAISE EXCEPTION 'Second consent changed the original consent for the same quote generation';
    END IF;

    BEGIN
        INSERT INTO orders (quote_id, quote_version, cart_id, cart_version, owner_id, channel, amount_minor, currency)
        VALUES (other_quote, 2, cart, 1, buyer, 'WEB', 21500, 'THB');
        RAISE EXCEPTION 'Second quote for the same cart version created another order';
    EXCEPTION WHEN unique_violation THEN
        NULL;
    END;

    INSERT INTO inventory_reservations (order_id, variant_id, qty, original_deadline, hold_until)
    VALUES (new_order, variant, 2, reservation_deadline, reservation_deadline)
    ON CONFLICT (order_id, variant_id) DO NOTHING;

    INSERT INTO confirmation_actions (
        action_hash, session_id, owner_id, channel, quote_id, quote_version, cart_id,
        cart_version, method, purpose, generation, order_id, expires_at
    ) VALUES (
        sha256(convert_to('fixture-change-action', 'UTF8')), shop_session, buyer, 'WEB',
        first_quote, 1, cart, 1, 'PROMPTPAY_QR', 'METHOD_CHANGE', 2, new_order, action_deadline
    ) RETURNING id INTO change_action;

    UPDATE orders SET generation = 2 WHERE id = new_order;
    INSERT INTO consents (
        action_id, order_id, session_id, owner_id, channel, quote_id, quote_version,
        generation, purpose, method, amount_minor, currency, expires_at
    ) VALUES (
        change_action, new_order, shop_session, buyer, 'WEB', first_quote, 1,
        2, 'METHOD_CHANGE', 'PROMPTPAY_QR', 21500, 'THB', action_deadline
    );

    IF (SELECT count(*) FROM orders WHERE cart_id = cart) <> 1
        OR (SELECT count(*) FROM inventory_reservations WHERE order_id = new_order) <> 1
        OR (SELECT sum(qty) FROM inventory_reservations WHERE order_id = new_order) <> 2
        OR (SELECT count(*) FROM consents WHERE order_id = new_order) <> 2
    THEN
        RAISE EXCEPTION 'Retry or method change duplicated an order or inventory reservation';
    END IF;

    UPDATE inventory_reservations
    SET extended_at = reservation_deadline, hold_until = reservation_deadline + interval '15 minutes'
    WHERE order_id = new_order AND variant_id = variant;

    BEGIN
        UPDATE inventory_reservations SET extended_at = reservation_deadline + interval '1 minute'
        WHERE order_id = new_order AND variant_id = variant;
        RAISE EXCEPTION 'Reservation extension was applied twice';
    EXCEPTION WHEN check_violation THEN
        NULL;
    END;

    UPDATE inventory_reservations SET state = 'CONSUMED'
    WHERE order_id = new_order AND variant_id = variant;
    BEGIN
        UPDATE inventory_reservations SET state = 'RELEASED'
        WHERE order_id = new_order AND variant_id = variant;
        RAISE EXCEPTION 'A consumed reservation was released';
    EXCEPTION WHEN check_violation THEN
        NULL;
    END;
END $$;

ROLLBACK;
