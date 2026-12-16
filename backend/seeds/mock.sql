INSERT INTO products (slug, name_th, name_en, category)
VALUES
    ('crew', 'เสื้อยืดคอกลม', 'Crew-neck tee', 'tops'),
    ('oxford', 'เสื้อเชิ้ตอ็อกซ์ฟอร์ด', 'Oxford shirt', 'tops'),
    ('hoodie', 'เสื้อฮู้ด', 'Pullover hoodie', 'layers'),
    ('knit', 'เสื้อถักคอกลม', 'Knit sweater', 'layers'),
    ('bomber', 'แจ็กเก็ตบอมเบอร์', 'Bomber jacket', 'layers'),
    ('tank', 'เสื้อกล้าม', 'Ribbed tank', 'tops'),
    ('trouser', 'กางเกงขายาวทรงตรง', 'Straight-leg trousers', 'bottoms'),
    ('short', 'กางเกงขาสั้น', 'Tailored shorts', 'bottoms')
ON CONFLICT (slug) DO NOTHING;

WITH prices (slug, sku_prefix, unit_price_minor) AS (
    VALUES
        ('crew', 'tee', 10000),
        ('oxford', 'oxford', 32000),
        ('hoodie', 'hoodie', 45000),
        ('knit', 'knit', 39000),
        ('bomber', 'bomber', 59000),
        ('tank', 'tank', 15000),
        ('trouser', 'trouser', 42000),
        ('short', 'short', 28000)
), colors (code, name_th, name_en) AS (
    VALUES
        ('black', 'ดำ', 'Black'),
        ('ivory', 'งาช้าง', 'Ivory'),
        ('moss', 'เขียวมอส', 'Moss'),
        ('navy', 'กรมท่า', 'Navy'),
        ('slate', 'เทาหิน', 'Slate'),
        ('clay', 'อิฐ', 'Clay'),
        ('wine', 'ไวน์', 'Wine')
), seeded_variants AS (
    INSERT INTO variants (product_id, sku, color_code, color_th, color_en, size, unit_price_minor)
    SELECT p.id, pr.sku_prefix || '-' || c.code || '-m', c.code, c.name_th, c.name_en, 'M', pr.unit_price_minor
    FROM prices pr
    JOIN products p ON p.slug = pr.slug
    CROSS JOIN colors c
    ON CONFLICT (sku) DO NOTHING
    RETURNING id
)
INSERT INTO inventory (variant_id, available)
SELECT id, 5 FROM seeded_variants
ON CONFLICT (variant_id) DO NOTHING;

INSERT INTO pricing_rules (version, tax_policy, tax_basis_points)
VALUES (1, 'INCLUSIVE', 700)
ON CONFLICT (version) DO NOTHING;

INSERT INTO shipping_rules (rule_version, shipping_option, service_area, fee_minor)
VALUES (1, 'STANDARD', 'bangkok', 3500)
ON CONFLICT (rule_version, shipping_option, service_area) DO NOTHING;

INSERT INTO promotions (rule_version, code, minimum_quantity, fixed_minor, maximum_discount_minor)
VALUES (1, 'pair-black-m', 2, 2000, 2000)
ON CONFLICT (rule_version, code) DO NOTHING;

INSERT INTO promotion_variants (promotion_id, variant_id)
SELECT pr.id, v.id
FROM promotions pr
JOIN variants v ON v.sku = 'tee-black-m'
WHERE pr.rule_version = 1 AND pr.code = 'pair-black-m'
ON CONFLICT (promotion_id, variant_id) DO NOTHING;
