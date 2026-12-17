\set ON_ERROR_STOP on
BEGIN;

-- SQL Tests: Verification of constraints
--------------------------------------------------------------------------------

-- Test 1: Reject second active attempt for the same order
DO $$
DECLARE
    test_order_id uuid := gen_random_uuid();
    test_quote_id uuid := gen_random_uuid();
    test_session_id uuid := gen_random_uuid();
    test_owner_id uuid := gen_random_uuid();
    test_cart_id uuid := gen_random_uuid();
    test_address_id uuid := gen_random_uuid();
    test_variant_id uuid := gen_random_uuid();
    test_action_id uuid;
    test_consent_id uuid;
    test_intent_id uuid;
BEGIN
    -- Setup minimal data for the test
    INSERT INTO sessions (id, owner_id, channel, cookie_hash, expires_at)
    VALUES (test_session_id, test_owner_id, 'WEB', sha256(convert_to(test_session_id::text, 'UTF8')), CURRENT_TIMESTAMP + interval '1 hour');

    INSERT INTO products (id, slug, name_th, name_en, category)
    VALUES (gen_random_uuid(), 'test-product', 'สินค้าทดสอบ', 'Test Product', 'tops');

    INSERT INTO variants (id, product_id, sku, color_code, color_th, color_en, size, unit_price_minor)
    SELECT test_variant_id, id, 'TEST-SKU-001', '#000000', 'ดำ', 'Black', 'M', 10000
    FROM products WHERE slug = 'test-product';

    INSERT INTO inventory (variant_id, available) VALUES (test_variant_id, 10);

    INSERT INTO carts (id, session_id, owner_id, channel)
    VALUES (test_cart_id, test_session_id, test_owner_id, 'WEB');

    INSERT INTO cart_items (cart_id, variant_id, quantity)
    VALUES (test_cart_id, test_variant_id, 1);

    INSERT INTO addresses (id, cart_id, owner_id, recipient, phone, address_line, postal_code, service_area)
    VALUES (test_address_id, test_cart_id, test_owner_id, 'Test User', '0812345678', '123 Test St', '10100', 'Bangkok');



    INSERT INTO quotes (id, cart_id, cart_version, owner_id, channel, version, address_ref, address_version,
                        shipping_option, rule_version, tax_policy, subtotal_minor, discount_minor,
                        shipping_minor, tax_minor, amount_minor, currency, methods, expires_at)
    VALUES (test_quote_id, test_cart_id, 1, test_owner_id, 'WEB', 1, test_address_id, 1,
            'standard', 1, 'INCLUSIVE', 10000, 0, 3500, 0, 13500, 'THB',
            ARRAY['LINK', 'PROMPTPAY_QR']::text[], CURRENT_TIMESTAMP + interval '30 minutes');

    INSERT INTO quote_items (quote_id, variant_id, quantity, unit_price_minor)
    VALUES (test_quote_id, test_variant_id, 1, 10000);

    INSERT INTO orders (id, quote_id, quote_version, cart_id, cart_version, owner_id, channel, amount_minor, currency)
    VALUES (test_order_id, test_quote_id, 1, test_cart_id, 1, test_owner_id, 'WEB', 13500, 'THB');

    INSERT INTO order_items (order_id, quote_id, variant_id, quantity, unit_price_minor)
    VALUES (test_order_id, test_quote_id, test_variant_id, 1, 10000);

    INSERT INTO confirmation_actions (id, action_hash, session_id, owner_id, channel, quote_id, quote_version,
                                      cart_id, cart_version, method, purpose, generation, expires_at)
    VALUES (gen_random_uuid(), sha256(convert_to('test-payment-action', 'UTF8')), test_session_id, test_owner_id, 'WEB',
            test_quote_id, 1, test_cart_id, 1, 'LINK', 'CHECKOUT', 1,
            CURRENT_TIMESTAMP + interval '30 minutes')
    RETURNING id INTO test_action_id;

    INSERT INTO consents (id, action_id, order_id, session_id, owner_id, channel, quote_id, quote_version,
                          generation, purpose, method, amount_minor, currency, expires_at)
    VALUES (gen_random_uuid(), test_action_id, test_order_id, test_session_id, test_owner_id, 'WEB',
            test_quote_id, 1, 1, 'CHECKOUT', 'LINK', 13500, 'THB',
            CURRENT_TIMESTAMP + interval '30 minutes')
    RETURNING id INTO test_consent_id;

    INSERT INTO payment_intents (id, consent_id, order_id, generation, method, mode, merchant_ref)
    VALUES (gen_random_uuid(), test_consent_id, test_order_id, 1, 'LINK', 'mock', 'MERCHANT-REF-' || test_order_id::text)
    RETURNING id INTO test_intent_id;

    -- Insert first active attempt (CREATED)
    INSERT INTO payment_attempts (intent_id, order_id, provider, mode, status)
    VALUES (test_intent_id, test_order_id, 'mock-provider', 'mock', 'CREATED');

    -- Try to insert second active attempt (PENDING) - should fail
    BEGIN
        INSERT INTO payment_attempts (intent_id, order_id, provider, mode, status)
        VALUES (test_intent_id, test_order_id, 'mock-provider-2', 'mock', 'PENDING');

        RAISE EXCEPTION 'TEST FAILED: Second active attempt was allowed';
    EXCEPTION
        WHEN unique_violation THEN
            RAISE NOTICE 'TEST PASSED: Second active attempt rejected (unique_violation)';
    END;

    INSERT INTO settlements (order_id, provider, mode, provider_ref, settled_at, amount_minor, currency)
    VALUES (test_order_id, 'mock-provider', 'mock', 'fixture-paid', CURRENT_TIMESTAMP, 13500, 'THB');
    BEGIN
        INSERT INTO settlements (order_id, provider, mode, provider_ref, settled_at, amount_minor, currency)
        VALUES (test_order_id, 'mock-provider', 'mock', 'fixture-paid-again', CURRENT_TIMESTAMP, 13500, 'THB');
        RAISE EXCEPTION 'Duplicate settlement was accepted';
    EXCEPTION WHEN unique_violation THEN
        RAISE NOTICE 'Duplicate settlement rejected';
    END;
END;
$$;

-- Test 2: Reject duplicate payment event
DO $$
DECLARE
    test_provider text := 'mock-provider';
    test_mode text := 'mock';
    test_event_key text := 'EVENT-' || gen_random_uuid()::text;
BEGIN
    -- Insert first event
    INSERT INTO payment_events (provider, mode, event_key, payload)
    VALUES (test_provider, test_mode, test_event_key, '{"status": "success"}'::jsonb);

    -- Try to insert duplicate event - should fail
    BEGIN
        INSERT INTO payment_events (provider, mode, event_key, payload)
        VALUES (test_provider, test_mode, test_event_key, '{"status": "duplicate"}'::jsonb);

        RAISE EXCEPTION 'TEST FAILED: Duplicate event was allowed';
    EXCEPTION
        WHEN unique_violation THEN
            RAISE NOTICE 'TEST PASSED: Duplicate event rejected (unique_violation)';
    END;

    -- Cleanup
    DELETE FROM payment_events WHERE provider = test_provider AND mode = test_mode AND event_key = test_event_key;
END;
$$;

ROLLBACK;
