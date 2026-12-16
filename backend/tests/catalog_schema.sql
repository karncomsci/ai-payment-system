\set ON_ERROR_STOP on

BEGIN;

DO $$
DECLARE
    web_owner uuid := gen_random_uuid();
    line_owner uuid := gen_random_uuid();
    web_session uuid;
    line_session uuid;
    web_cart uuid;
    line_cart uuid;
    web_address uuid;
    line_address uuid;
    web_quote uuid;
    black_medium uuid;
BEGIN
    IF (SELECT count(*) FROM products) <> 8 OR (SELECT count(*) FROM variants) <> 56
        OR (SELECT count(*) FROM inventory) <> 56
    THEN
        RAISE EXCEPTION 'Expected 56 sample variants across eight products with stock rows';
    END IF;

    SELECT v.id INTO STRICT black_medium
    FROM variants v
    JOIN inventory i ON i.variant_id = v.id
    JOIN promotions p ON p.code = 'pair-black-m' AND p.rule_version = 1
    JOIN promotion_variants pv ON pv.promotion_id = p.id AND pv.variant_id = v.id
    JOIN shipping_rules s
        ON s.rule_version = p.rule_version AND s.service_area = 'bangkok' AND s.shipping_option = 'STANDARD'
    JOIN pricing_rules pr ON pr.version = p.rule_version
    WHERE v.sku = 'tee-black-m' AND v.unit_price_minor = 10000
        AND v.size = 'M' AND v.color_code = 'black'
        AND i.available = 5 AND i.reserved = 0 AND i.sold = 0
        AND p.minimum_quantity = 2 AND p.fixed_minor = 2000 AND s.fee_minor = 3500
        AND pr.tax_policy = 'INCLUSIVE' AND pr.tax_basis_points = 700;

    BEGIN
        INSERT INTO variants (product_id, sku, color_code, color_th, color_en, size, unit_price_minor)
        SELECT product_id, sku, color_code, color_th, color_en, 'L', unit_price_minor
        FROM variants WHERE id = black_medium;
        RAISE EXCEPTION 'Duplicate SKU was accepted';
    EXCEPTION WHEN unique_violation THEN
        NULL;
    END;

    BEGIN
        UPDATE variants SET unit_price_minor = -1 WHERE id = black_medium;
        RAISE EXCEPTION 'Negative unit price was accepted';
    EXCEPTION WHEN check_violation THEN
        NULL;
    END;

    BEGIN
        UPDATE inventory SET available = -1 WHERE variant_id = black_medium;
        RAISE EXCEPTION 'Negative inventory was accepted';
    EXCEPTION WHEN check_violation THEN
        NULL;
    END;

    INSERT INTO sessions (owner_id, channel, cookie_hash, expires_at)
    VALUES (web_owner, 'WEB', sha256(convert_to('catalog-test-cookie', 'UTF8')), CURRENT_TIMESTAMP + interval '1 hour')
    RETURNING id INTO web_session;

    INSERT INTO sessions (owner_id, channel, line_destination, line_user_id, expires_at)
    VALUES (line_owner, 'LINE', 'fixture-oa', 'fixture-user', CURRENT_TIMESTAMP + interval '1 hour')
    RETURNING id INTO line_session;

    INSERT INTO carts (session_id, owner_id, channel) VALUES (web_session, web_owner, 'WEB')
    RETURNING id INTO web_cart;
    INSERT INTO carts (session_id, owner_id, channel) VALUES (line_session, line_owner, 'LINE')
    RETURNING id INTO line_cart;

    BEGIN
        INSERT INTO carts (session_id, owner_id, channel) VALUES (web_session, line_owner, 'WEB');
        RAISE EXCEPTION 'Cart with mismatched session owner was accepted';
    EXCEPTION WHEN foreign_key_violation THEN
        NULL;
    END;

    INSERT INTO cart_items (cart_id, variant_id, quantity) VALUES (web_cart, black_medium, 2);

    BEGIN
        UPDATE cart_items SET quantity = 0 WHERE cart_id = web_cart AND variant_id = black_medium;
        RAISE EXCEPTION 'Zero-quantity cart row was accepted';
    EXCEPTION WHEN check_violation THEN
        NULL;
    END;

    INSERT INTO addresses (cart_id, owner_id, recipient, phone, address_line, postal_code, service_area)
    VALUES (web_cart, web_owner, 'Fixture recipient', 'fixture', 'Fixture address', '10110', 'bangkok')
    RETURNING id INTO web_address;
    INSERT INTO addresses (cart_id, owner_id, recipient, phone, address_line, postal_code, service_area)
    VALUES (line_cart, line_owner, 'Fixture recipient', 'fixture', 'Fixture address', '10110', 'bangkok')
    RETURNING id INTO line_address;

    INSERT INTO form_grants (cart_id, cart_version, owner_id, channel, purpose, token_hash, expires_at)
    VALUES (line_cart, 1, line_owner, 'LINE', 'ADDRESS',
        sha256(convert_to('catalog-test-grant', 'UTF8')), CURRENT_TIMESTAMP + interval '10 minutes');

    INSERT INTO quotes (
        cart_id, cart_version, owner_id, channel, version, address_ref, address_version,
        shipping_option, rule_version, tax_policy, subtotal_minor, discount_minor,
        shipping_minor, tax_minor, amount_minor, methods, expires_at
    ) VALUES (
        web_cart, 1, web_owner, 'WEB', 1, web_address, 1, 'STANDARD', 1, 'INCLUSIVE',
        20000, 2000, 3500, 1407, 21500, ARRAY['LINK', 'PROMPTPAY_QR'], CURRENT_TIMESTAMP + interval '10 minutes'
    ) RETURNING id INTO web_quote;

    INSERT INTO quote_items (quote_id, variant_id, quantity, unit_price_minor)
    VALUES (web_quote, black_medium, 2, 10000);

    BEGIN
        INSERT INTO quotes (
            cart_id, cart_version, owner_id, channel, version, address_ref, address_version,
            shipping_option, rule_version, tax_policy, subtotal_minor, discount_minor,
            shipping_minor, tax_minor, amount_minor, methods, expires_at
        ) VALUES (
            web_cart, 1, web_owner, 'WEB', 2, line_address, 1, 'STANDARD', 1, 'INCLUSIVE',
            20000, 2000, 3500, 1407, 21500, ARRAY['LINK'], CURRENT_TIMESTAMP + interval '10 minutes'
        );
        RAISE EXCEPTION 'Quote accepted an address from a different cart and owner';
    EXCEPTION WHEN foreign_key_violation THEN
        NULL;
    END;

    BEGIN
        INSERT INTO quotes (
            cart_id, cart_version, owner_id, channel, version, address_ref, address_version,
            shipping_option, rule_version, tax_policy, subtotal_minor, discount_minor,
            shipping_minor, tax_minor, amount_minor, methods, expires_at
        ) VALUES (
            line_cart, 1, line_owner, 'LINE', 1, line_address, 1, 'STANDARD', 1, 'INCLUSIVE',
            20000, 2000, 3500, 1407, 21500, ARRAY['LINK', 'PROMPTPAY_QR'], CURRENT_TIMESTAMP + interval '10 minutes'
        );
        RAISE EXCEPTION 'LINE accepted a QR method';
    EXCEPTION WHEN check_violation THEN
        NULL;
    END;

    BEGIN
        INSERT INTO quotes (
            cart_id, cart_version, owner_id, channel, version, address_ref, address_version,
            shipping_option, rule_version, tax_policy, subtotal_minor, discount_minor,
            shipping_minor, tax_minor, amount_minor, methods, expires_at
        ) VALUES (
            line_cart, 1, line_owner, 'LINE', 1, line_address, 1, 'STANDARD', 1, 'INCLUSIVE',
            20000, 2000, 3500, 1407, 22907, ARRAY['LINK'], CURRENT_TIMESTAMP + interval '10 minutes'
        );
        RAISE EXCEPTION 'Included tax was charged a second time';
    EXCEPTION WHEN check_violation THEN
        NULL;
    END;

    BEGIN
        UPDATE quote_items SET unit_price_minor = 1 WHERE quote_id = web_quote AND variant_id = black_medium;
        RAISE EXCEPTION 'Quote item price was overwritten';
    EXCEPTION WHEN check_violation THEN
        NULL;
    END;

    BEGIN
        UPDATE quotes SET expires_at = expires_at + interval '1 minute' WHERE id = web_quote;
        RAISE EXCEPTION 'Quote snapshot was edited';
    EXCEPTION WHEN check_violation THEN
        NULL;
    END;

    UPDATE carts SET version = 2 WHERE id = web_cart;
    UPDATE addresses SET version = 2 WHERE id = web_address;
    UPDATE variants SET unit_price_minor = 12000 WHERE id = black_medium;

    IF NOT EXISTS (
        SELECT 1 FROM quotes q
        JOIN quote_items qi ON qi.quote_id = q.id
        WHERE q.id = web_quote AND q.cart_version = 1 AND q.address_version = 1
            AND q.amount_minor = 21500 AND qi.unit_price_minor = 10000
    ) THEN
        RAISE EXCEPTION 'Old quote changed after editing live cart, address or price';
    END IF;
END $$;

ROLLBACK;
