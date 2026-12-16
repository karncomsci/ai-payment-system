ALTER TABLE sessions
    ADD CONSTRAINT sessions_identity_key UNIQUE (id, owner_id, channel);

CREATE TABLE products (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    slug text NOT NULL UNIQUE CHECK (btrim(slug) <> ''),
    name_th text NOT NULL CHECK (btrim(name_th) <> ''),
    name_en text NOT NULL CHECK (btrim(name_en) <> ''),
    category text NOT NULL CHECK (category IN ('tops', 'layers', 'bottoms')),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE variants (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    product_id uuid NOT NULL REFERENCES products (id),
    sku text NOT NULL UNIQUE CHECK (btrim(sku) <> ''),
    color_code text NOT NULL CHECK (btrim(color_code) <> ''),
    color_th text NOT NULL CHECK (btrim(color_th) <> ''),
    color_en text NOT NULL CHECK (btrim(color_en) <> ''),
    size text NOT NULL CHECK (btrim(size) <> ''),
    unit_price_minor bigint NOT NULL CHECK (unit_price_minor >= 0),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (product_id, color_code, size)
);

CREATE TABLE inventory (
    variant_id uuid PRIMARY KEY REFERENCES variants (id),
    available integer NOT NULL DEFAULT 0 CHECK (available >= 0),
    reserved integer NOT NULL DEFAULT 0 CHECK (reserved >= 0),
    sold integer NOT NULL DEFAULT 0 CHECK (sold >= 0),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE carts (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    session_id uuid NOT NULL,
    owner_id uuid NOT NULL,
    channel text NOT NULL CHECK (channel IN ('WEB', 'LINE')),
    version bigint NOT NULL DEFAULT 1 CHECK (version > 0),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (id, owner_id, channel),
    UNIQUE (id, owner_id),
    FOREIGN KEY (session_id, owner_id, channel) REFERENCES sessions (id, owner_id, channel)
);

CREATE INDEX carts_session_id ON carts (session_id);

CREATE TABLE cart_items (
    cart_id uuid NOT NULL REFERENCES carts (id),
    variant_id uuid NOT NULL REFERENCES variants (id),
    quantity integer NOT NULL CHECK (quantity > 0),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (cart_id, variant_id)
);

CREATE TABLE addresses (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    cart_id uuid NOT NULL,
    owner_id uuid NOT NULL,
    version bigint NOT NULL DEFAULT 1 CHECK (version > 0),
    recipient text NOT NULL CHECK (btrim(recipient) <> ''),
    phone text NOT NULL CHECK (btrim(phone) <> ''),
    address_line text NOT NULL CHECK (btrim(address_line) <> ''),
    postal_code text NOT NULL CHECK (btrim(postal_code) <> ''),
    service_area text NOT NULL CHECK (btrim(service_area) <> ''),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (id, cart_id, owner_id),
    FOREIGN KEY (cart_id, owner_id) REFERENCES carts (id, owner_id)
);

CREATE TABLE form_grants (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    cart_id uuid NOT NULL,
    cart_version bigint NOT NULL CHECK (cart_version > 0),
    owner_id uuid NOT NULL,
    channel text NOT NULL CHECK (channel = 'LINE'),
    purpose text NOT NULL CHECK (purpose = 'ADDRESS'),
    token_hash bytea NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    expires_at timestamptz NOT NULL CHECK (expires_at > created_at),
    used_at timestamptz CHECK (used_at >= created_at AND used_at < expires_at),
    FOREIGN KEY (cart_id, owner_id, channel) REFERENCES carts (id, owner_id, channel)
);

CREATE TABLE pricing_rules (
    version bigint PRIMARY KEY CHECK (version > 0),
    tax_policy text NOT NULL CHECK (tax_policy IN ('INCLUSIVE', 'EXCLUSIVE')),
    tax_basis_points integer NOT NULL CHECK (tax_basis_points BETWEEN 0 AND 10000),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (version, tax_policy)
);

CREATE TABLE promotions (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    rule_version bigint NOT NULL REFERENCES pricing_rules (version),
    code text NOT NULL CHECK (btrim(code) <> ''),
    coupon text CHECK (btrim(coupon) <> ''),
    minimum_quantity integer NOT NULL CHECK (minimum_quantity > 0),
    fixed_minor bigint CHECK (fixed_minor >= 0),
    percentage_basis_points integer CHECK (percentage_basis_points BETWEEN 0 AND 10000),
    maximum_discount_minor bigint CHECK (maximum_discount_minor >= 0),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (rule_version, code),
    UNIQUE (rule_version, coupon),
    CHECK ((fixed_minor IS NOT NULL) <> (percentage_basis_points IS NOT NULL))
);

CREATE TABLE promotion_variants (
    promotion_id uuid NOT NULL REFERENCES promotions (id),
    variant_id uuid NOT NULL REFERENCES variants (id),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (promotion_id, variant_id)
);

CREATE TABLE shipping_rules (
    rule_version bigint NOT NULL REFERENCES pricing_rules (version),
    shipping_option text NOT NULL CHECK (btrim(shipping_option) <> ''),
    service_area text NOT NULL CHECK (btrim(service_area) <> ''),
    fee_minor bigint NOT NULL CHECK (fee_minor >= 0),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (rule_version, shipping_option, service_area)
);

-- Version values are snapshots. Foreign keys bind identities without tying history
-- to the mutable current cart and address versions.
CREATE TABLE quotes (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    cart_id uuid NOT NULL,
    cart_version bigint NOT NULL CHECK (cart_version > 0),
    owner_id uuid NOT NULL,
    channel text NOT NULL CHECK (channel IN ('WEB', 'LINE')),
    version bigint NOT NULL CHECK (version > 0),
    address_ref uuid NOT NULL,
    address_version bigint NOT NULL CHECK (address_version > 0),
    shipping_option text NOT NULL CHECK (btrim(shipping_option) <> ''),
    rule_version bigint NOT NULL,
    tax_policy text NOT NULL,
    subtotal_minor bigint NOT NULL CHECK (subtotal_minor >= 0),
    discount_minor bigint NOT NULL CHECK (discount_minor BETWEEN 0 AND subtotal_minor),
    shipping_minor bigint NOT NULL CHECK (shipping_minor >= 0),
    tax_minor bigint NOT NULL CHECK (tax_minor >= 0),
    amount_minor bigint NOT NULL CHECK (amount_minor >= 0),
    currency text NOT NULL DEFAULT 'THB' CHECK (currency = 'THB'),
    methods text[] NOT NULL,
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    expires_at timestamptz NOT NULL CHECK (expires_at > created_at),
    UNIQUE (cart_id, version),
    UNIQUE (id, version),
    FOREIGN KEY (cart_id, owner_id, channel) REFERENCES carts (id, owner_id, channel),
    FOREIGN KEY (address_ref, cart_id, owner_id) REFERENCES addresses (id, cart_id, owner_id),
    FOREIGN KEY (rule_version, tax_policy) REFERENCES pricing_rules (version, tax_policy),
    CHECK (
        methods = ARRAY['LINK']
        OR (
            channel = 'WEB'
            AND methods IN (ARRAY['PROMPTPAY_QR'], ARRAY['LINK', 'PROMPTPAY_QR'], ARRAY['PROMPTPAY_QR', 'LINK'])
        )
    ),
    CHECK (
        amount_minor = subtotal_minor - discount_minor + shipping_minor
            + CASE WHEN tax_policy = 'EXCLUSIVE' THEN tax_minor ELSE 0 END
        AND (tax_policy <> 'INCLUSIVE' OR tax_minor <= amount_minor)
    )
);

CREATE TABLE quote_items (
    quote_id uuid NOT NULL REFERENCES quotes (id),
    variant_id uuid NOT NULL REFERENCES variants (id),
    quantity integer NOT NULL CHECK (quantity > 0),
    unit_price_minor bigint NOT NULL CHECK (unit_price_minor >= 0),
    created_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (quote_id, variant_id)
);

CREATE FUNCTION reject_quote_snapshot_update() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION 'Quote snapshots cannot be updated'
        USING ERRCODE = 'check_violation';
END;
$$;

CREATE TRIGGER quotes_snapshot_immutable
    BEFORE UPDATE ON quotes
    FOR EACH ROW EXECUTE FUNCTION reject_quote_snapshot_update();

CREATE TRIGGER quote_items_snapshot_immutable
    BEFORE UPDATE ON quote_items
    FOR EACH ROW EXECUTE FUNCTION reject_quote_snapshot_update();
