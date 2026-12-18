use std::time::{Duration, SystemTime};

use application::cart::{CartError, get_cart, get_variant, search_products, update_cart_item};
use application::identity::{ChannelBinding, Session, VerifiedIdentity};
use application::quote::{QuoteError, QuoteRequest, create_quote, get_quote};
use domain::pricing::PricingError;
use sqlx::PgPool;
use uuid::Uuid;

async fn session(pool: &PgPool, owner: Uuid, binding: ChannelBinding<'_>) -> String {
    let (channel, cookie, destination, user_id) = match binding {
        ChannelBinding::Web => ("WEB", Some(vec![0u8; 32]), None, None),
        ChannelBinding::Line {
            destination,
            user_id,
        } => ("LINE", None, Some(destination), Some(user_id)),
    };
    sqlx::query_scalar(
        "INSERT INTO sessions (owner_id, channel, cookie_hash, line_destination, line_user_id, expires_at)
         VALUES ($1, $2, $3, $4, $5, now() + interval '1 hour') RETURNING id::text",
    )
    .bind(owner)
    .bind(channel)
    .bind(cookie)
    .bind(destination)
    .bind(user_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn cart(pool: &PgPool, session: &str) -> (Uuid, Uuid) {
    let cart_id: Uuid = sqlx::query_scalar(
        "INSERT INTO carts (session_id, owner_id, channel)
         SELECT id, owner_id, channel FROM sessions WHERE id = $1::text::uuid RETURNING id",
    )
    .bind(session)
    .fetch_one(pool)
    .await
    .unwrap();
    let address_id = sqlx::query_scalar(
        "INSERT INTO addresses (cart_id, owner_id, recipient, phone, address_line, postal_code, service_area)
         SELECT id, owner_id, 'Test buyer', '0000000000', 'Fixture address', '10110', 'bangkok'
         FROM carts WHERE id = $1 RETURNING id",
    )
    .bind(cart_id)
    .fetch_one(pool)
    .await
    .unwrap();
    (cart_id, address_id)
}

#[sqlx::test(migrations = "../../migrations")]
async fn carts_and_quotes_use_verified_scope_and_current_checkout_inputs(pool: PgPool) {
    sqlx::raw_sql(include_str!("../../../seeds/mock.sql"))
        .execute(&pool)
        .await
        .unwrap();

    let binding = ChannelBinding::Line {
        destination: "test",
        user_id: "buyer",
    };
    let owner = Uuid::new_v4();
    let other_owner = Uuid::new_v4();
    let line_id = session(&pool, owner, binding).await;
    let second_line_id = session(&pool, owner, binding).await;
    let web_id = session(&pool, other_owner, ChannelBinding::Web).await;
    let (line_cart, line_address) = cart(&pool, &line_id).await;
    let (web_cart, web_address) = cart(&pool, &web_id).await;

    let now = SystemTime::now();
    let owner = owner.to_string();
    let other_owner = other_owner.to_string();
    let line = Session {
        id: &line_id,
        owner_id: &owner,
        binding,
        expires_at: now + Duration::from_secs(60),
    };
    let second_line = Session {
        id: &second_line_id,
        ..line
    };
    let web = Session {
        id: &web_id,
        owner_id: &other_owner,
        binding: ChannelBinding::Web,
        ..line
    };
    let buyer = line
        .authorize(
            VerifiedIdentity {
                session_id: &line_id,
                binding,
            },
            now,
        )
        .unwrap();
    let same_owner_other_session = second_line
        .authorize(
            VerifiedIdentity {
                session_id: &second_line_id,
                binding,
            },
            now,
        )
        .unwrap();
    let web_buyer = web
        .authorize(
            VerifiedIdentity {
                session_id: &web_id,
                binding: ChannelBinding::Web,
            },
            now,
        )
        .unwrap();

    let product = search_products(&pool, "TEE-BLACK-M")
        .await
        .unwrap()
        .pop()
        .unwrap();
    let variant = product.variant_id;
    assert_eq!(
        get_variant(&pool, variant)
            .await
            .unwrap()
            .unwrap()
            .available,
        5
    );
    assert!(matches!(
        get_cart(&pool, &same_owner_other_session, line_cart).await,
        Err(CartError::NotFound)
    ));
    assert!(matches!(
        update_cart_item(&pool, &buyer, line_cart, variant, 6, 1).await,
        Err(CartError::OutOfStock)
    ));
    let version = update_cart_item(&pool, &buyer, line_cart, variant, 1, 1)
        .await
        .unwrap();
    let (first, second) = tokio::join!(
        update_cart_item(&pool, &buyer, line_cart, variant, 2, version),
        update_cart_item(&pool, &buyer, line_cart, variant, 2, version),
    );
    let current_version = match (first, second) {
        (Ok(new), Err(CartError::VersionConflict)) | (Err(CartError::VersionConflict), Ok(new)) => {
            new
        }
        other => panic!("expected exactly one update, got {other:?}"),
    };
    assert_eq!(
        get_cart(&pool, &buyer, line_cart).await.unwrap().items[0].quantity,
        2
    );
    let request = |address_id, coupon| QuoteRequest {
        cart_id: line_cart,
        cart_version: current_version,
        address_id,
        shipping_option: "STANDARD",
        coupon,
    };

    assert!(matches!(
        create_quote(&pool, &buyer, request(web_address, None), 10).await,
        Err(QuoteError::AddressNotOwned)
    ));
    assert!(matches!(
        create_quote(&pool, &buyer, request(line_address, Some("invalid")), 10).await,
        Err(QuoteError::Pricing(PricingError::InvalidCoupon))
    ));
    let quote = create_quote(&pool, &buyer, request(line_address, None), 10)
        .await
        .unwrap();
    assert_eq!(
        (
            quote.subtotal_minor,
            quote.discount_minor,
            quote.shipping_minor,
            quote.tax_minor,
            quote.amount_minor
        ),
        (20_000, 2_000, 3_500, 1_407, 21_500)
    );
    assert_eq!(quote.methods, ["LINK"]);
    assert_eq!(quote.items[0].unit_price_minor, 10_000);
    assert!(matches!(
        get_quote(&pool, &same_owner_other_session, quote.quote_id).await,
        Err(QuoteError::NotFound)
    ));
    assert_eq!(
        get_quote(&pool, &buyer, quote.quote_id)
            .await
            .unwrap()
            .amount_minor,
        21_500
    );

    let newer = create_quote(&pool, &buyer, request(line_address, None), 10)
        .await
        .unwrap();
    assert_eq!(newer.version, quote.version + 1);
    assert!(matches!(
        get_quote(&pool, &buyer, quote.quote_id).await,
        Err(QuoteError::Invalidated)
    ));

    let web_version = update_cart_item(&pool, &web_buyer, web_cart, variant, 2, 1)
        .await
        .unwrap();
    let web_quote = create_quote(
        &pool,
        &web_buyer,
        QuoteRequest {
            cart_id: web_cart,
            cart_version: web_version,
            address_id: web_address,
            shipping_option: "STANDARD",
            coupon: None,
        },
        10,
    )
    .await
    .unwrap();
    assert_eq!(web_quote.methods, ["LINK", "PROMPTPAY_QR"]);
    assert_eq!(web_quote.amount_minor, quote.amount_minor);

    sqlx::query("UPDATE addresses SET version = version + 1 WHERE id = $1")
        .bind(line_address)
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        get_quote(&pool, &buyer, newer.quote_id).await,
        Err(QuoteError::Invalidated)
    ));
    let after_address = create_quote(&pool, &buyer, request(line_address, None), 10)
        .await
        .unwrap();
    assert_eq!(after_address.address_version, quote.address_version + 1);

    sqlx::query("UPDATE variants SET unit_price_minor = 11000 WHERE id = $1")
        .bind(variant)
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        get_quote(&pool, &buyer, after_address.quote_id).await,
        Err(QuoteError::Invalidated)
    ));
    let after_price = create_quote(&pool, &buyer, request(line_address, None), 10)
        .await
        .unwrap();
    assert_eq!(after_price.amount_minor, 23_500);

    sqlx::raw_sql(
        "INSERT INTO pricing_rules (version, tax_policy, tax_basis_points) VALUES (2, 'INCLUSIVE', 700);
         INSERT INTO shipping_rules (rule_version, shipping_option, service_area, fee_minor)
         VALUES (2, 'STANDARD', 'bangkok', 4000);",
    ).execute(&pool).await.unwrap();
    assert!(matches!(
        get_quote(&pool, &buyer, after_price.quote_id).await,
        Err(QuoteError::Invalidated)
    ));
    let after_rules = create_quote(&pool, &buyer, request(line_address, None), 10)
        .await
        .unwrap();
    assert_eq!(
        (after_rules.rule_version, after_rules.amount_minor),
        (2, 26_000)
    );

    update_cart_item(&pool, &buyer, line_cart, variant, 0, current_version)
        .await
        .unwrap();
    assert!(
        get_cart(&pool, &buyer, line_cart)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    assert!(matches!(
        get_quote(&pool, &buyer, after_rules.quote_id).await,
        Err(QuoteError::Invalidated)
    ));
    let preserved: (i64, chrono::DateTime<chrono::Utc>) =
        sqlx::query_as("SELECT amount_minor, expires_at FROM quotes WHERE id = $1")
            .bind(quote.quote_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(preserved, (quote.amount_minor, quote.expires_at));
}

#[sqlx::test(migrations = "../../migrations")]
async fn catalog_matches_complete_sizes_colors_and_alternative_products(pool: PgPool) {
    sqlx::raw_sql(include_str!("../../../seeds/mock.sql"))
        .execute(&pool)
        .await
        .unwrap();
    for query in ["unmatched", "black tee L", "brandnew", "a"] {
        assert!(search_products(&pool, query).await.unwrap().is_empty());
    }
    let matches = search_products(&pool, "เสื้อยืดสีดำ ไซซ์ M AND navy hoodie")
        .await
        .unwrap();
    let skus: Vec<_> = matches.iter().map(|item| item.sku.as_str()).collect();
    assert_eq!(skus, ["tee-black-m", "hoodie-navy-m"]);
}
