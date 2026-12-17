use std::time::{Duration, SystemTime};

use application::cart::{CartError, update_cart_item};
use application::checkout::{
    CheckoutError, ConfirmCheckout, PaymentMethod, confirm_checkout, issue_checkout_action,
};
use application::identity::{ChannelBinding, Principal, Session, VerifiedIdentity};
use application::quote::{Quote, QuoteError, QuoteRequest, create_quote, get_quote};
use sqlx::PgPool;
use uuid::Uuid;

struct Shopper {
    session_id: String,
    owner_id: String,
    cart_id: Uuid,
    address_id: Uuid,
    binding: ChannelBinding<'static>,
}

impl Shopper {
    fn principal(&self) -> Principal<'_> {
        let now = SystemTime::now();
        Session {
            id: &self.session_id,
            owner_id: &self.owner_id,
            binding: self.binding,
            expires_at: now + Duration::from_secs(600),
        }
        .authorize(
            VerifiedIdentity {
                session_id: &self.session_id,
                binding: self.binding,
            },
            now,
        )
        .unwrap()
    }
}

async fn shopper(pool: &PgPool, binding: ChannelBinding<'static>) -> Shopper {
    let owner = Uuid::new_v4();
    let (channel, destination, user_id) = match binding {
        ChannelBinding::Web => ("WEB", None, None),
        ChannelBinding::Line {
            destination,
            user_id,
        } => ("LINE", Some(destination), Some(user_id)),
    };
    let session_id: Uuid = sqlx::query_scalar(
        "INSERT INTO sessions (owner_id, channel, cookie_hash, line_destination, line_user_id, expires_at)
         VALUES ($1, $2, CASE WHEN $2 = 'WEB' THEN sha256(uuid_send($1)) END, $3, $4,
                 now() + interval '1 hour')
         RETURNING id",
    )
    .bind(owner)
    .bind(channel)
    .bind(destination)
    .bind(user_id)
    .fetch_one(pool)
    .await
    .unwrap();

    let cart_id: Uuid = sqlx::query_scalar(
        "INSERT INTO carts (session_id, owner_id, channel) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(session_id)
    .bind(owner)
    .bind(channel)
    .fetch_one(pool)
    .await
    .unwrap();
    let address_id = sqlx::query_scalar(
        "INSERT INTO addresses (cart_id, owner_id, recipient, phone, address_line, postal_code, service_area)
         VALUES ($1, $2, 'Fixture buyer', 'fixture', 'Fixture address', '10110', 'bangkok') RETURNING id",
    )
    .bind(cart_id)
    .bind(owner)
    .fetch_one(pool)
    .await
    .unwrap();
    Shopper {
        session_id: session_id.to_string(),
        owner_id: owner.to_string(),
        cart_id,
        address_id,
        binding,
    }
}

async fn seed(pool: &PgPool) -> Uuid {
    sqlx::raw_sql(include_str!("../../../seeds/mock.sql"))
        .execute(pool)
        .await
        .unwrap();
    sqlx::query_scalar("SELECT id FROM variants WHERE sku = 'tee-black-m'")
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn quote(pool: &PgPool, shopper: &Shopper, items: &[(Uuid, i32)]) -> Quote {
    let mut cart_version = 1;
    for &(variant_id, quantity) in items {
        cart_version = update_cart_item(
            pool,
            &shopper.principal(),
            shopper.cart_id,
            variant_id,
            quantity,
            cart_version,
        )
        .await
        .unwrap();
    }
    create_quote(
        pool,
        &shopper.principal(),
        QuoteRequest {
            cart_id: shopper.cart_id,
            cart_version,
            address_id: shopper.address_id,
            shipping_option: "STANDARD",
            coupon: None,
        },
        10,
    )
    .await
    .unwrap()
}

async fn button(
    pool: &PgPool,
    shopper: &Shopper,
    quote: &Quote,
    method: PaymentMethod,
) -> ConfirmCheckout {
    let action_ref = issue_checkout_action(
        pool,
        &shopper.principal(),
        quote.quote_id,
        quote.version,
        method,
    )
    .await
    .unwrap();
    ConfirmCheckout {
        quote_id: quote.quote_id,
        quote_version: quote.version,
        action_ref,
        method,
    }
}

async fn stock(pool: &PgPool, variant_id: Uuid) -> (i32, i32, i32) {
    sqlx::query_as("SELECT available, reserved, sold FROM inventory WHERE variant_id = $1")
        .bind(variant_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn checkout_counts(pool: &PgPool) -> (i64, i64, i64, i64, i64, i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT count(*) FROM orders), (SELECT count(*) FROM order_items),
                (SELECT count(*) FROM consents), (SELECT count(*) FROM inventory_reservations),
                (SELECT count(*) FROM payment_intents), (SELECT count(*) FROM payment_attempts),
                (SELECT count(*) FROM outbox_jobs)",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn concurrent_clicks_share_one_order_intent_key_and_create_job(pool: PgPool) {
    let variant = seed(&pool).await;
    let web = shopper(&pool, ChannelBinding::Web).await;
    let quote = quote(&pool, &web, &[(variant, 2)]).await;
    let click = button(&pool, &web, &quote, PaymentMethod::PromptpayQr).await;
    let different_button = button(&pool, &web, &quote, PaymentMethod::Link).await;
    let principal = web.principal();

    let (first, second) = tokio::join!(
        confirm_checkout(&pool, &principal, click, 15),
        confirm_checkout(&pool, &principal, click, 15),
    );
    let (first, second) = (first.unwrap(), second.unwrap());
    assert_eq!(first.order_id, second.order_id);
    assert_eq!(first.payment_intent_id, second.payment_intent_id);
    assert_eq!(first.idempotency_key, second.idempotency_key);
    assert_eq!(first.amount_minor, 21_500);
    assert_eq!(first.status, "PENDING_PAYMENT");
    assert_eq!(checkout_counts(&pool).await, (1, 1, 1, 1, 1, 1, 1));
    assert_eq!(stock(&pool, variant).await, (3, 2, 0));

    let (method, attempt, key, payload): (String, String, String, serde_json::Value) =
        sqlx::query_as(
            "SELECT i.method, a.status, j.business_key, j.payload
         FROM payment_intents i JOIN payment_attempts a ON a.intent_id = i.id
         JOIN outbox_jobs j ON j.business_key = i.id::text WHERE j.kind = 'create_payment'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(method, "PROMPTPAY_QR");
    assert_eq!(attempt, "CREATED");
    assert_eq!(key, first.payment_intent_id.to_string());
    assert_eq!(
        payload,
        serde_json::json!({"intent_id": first.payment_intent_id})
    );
    assert!(matches!(
        confirm_checkout(&pool, &principal, different_button, 15).await,
        Err(CheckoutError::Quote(QuoteError::Invalidated))
    ));
    assert!(matches!(
        update_cart_item(
            &pool,
            &principal,
            web.cart_id,
            variant,
            1,
            quote.cart_version
        )
        .await,
        Err(CartError::Closed)
    ));
    assert_eq!(checkout_counts(&pool).await, (1, 1, 1, 1, 1, 1, 1));
}

#[sqlx::test(migrations = "../../migrations")]
async fn web_and_line_cannot_both_reserve_the_last_item(pool: PgPool) {
    let variant = seed(&pool).await;
    sqlx::query("UPDATE inventory SET available = 1 WHERE variant_id = $1")
        .bind(variant)
        .execute(&pool)
        .await
        .unwrap();
    let web = shopper(&pool, ChannelBinding::Web).await;
    let line = shopper(
        &pool,
        ChannelBinding::Line {
            destination: "oa",
            user_id: "line-buyer",
        },
    )
    .await;
    let web_quote = quote(&pool, &web, &[(variant, 1)]).await;
    let line_quote = quote(&pool, &line, &[(variant, 1)]).await;
    assert!(matches!(
        issue_checkout_action(
            &pool,
            &line.principal(),
            line_quote.quote_id,
            line_quote.version,
            PaymentMethod::PromptpayQr
        )
        .await,
        Err(CheckoutError::InvalidAction)
    ));
    let web_click = button(&pool, &web, &web_quote, PaymentMethod::Link).await;
    let line_click = button(&pool, &line, &line_quote, PaymentMethod::Link).await;
    let web_principal = web.principal();
    let line_principal = line.principal();
    let start = tokio::sync::Barrier::new(2);
    let (a, b) = tokio::join!(
        async {
            start.wait().await;
            confirm_checkout(&pool, &web_principal, web_click, 15).await
        },
        async {
            start.wait().await;
            confirm_checkout(&pool, &line_principal, line_click, 15).await
        },
    );
    assert!(matches!(
        (a, b),
        (Ok(_), Err(CheckoutError::OutOfStock)) | (Err(CheckoutError::OutOfStock), Ok(_))
    ));
    assert_eq!(checkout_counts(&pool).await, (1, 1, 1, 1, 1, 1, 1));
    assert_eq!(stock(&pool, variant).await, (0, 1, 0));
}

#[sqlx::test(migrations = "../../migrations")]
async fn replay_after_quote_expiry_checks_the_binding_and_returns_current_status(pool: PgPool) {
    let variant = seed(&pool).await;
    let web = shopper(&pool, ChannelBinding::Web).await;
    let other = shopper(&pool, ChannelBinding::Web).await;
    let initial_quote = quote(&pool, &web, &[(variant, 1)]).await;

    // Use a short-lived quote to exercise both expiries with the real database clock.
    let quote_id: Uuid = sqlx::query_scalar(
        "WITH short_quote AS (
             INSERT INTO quotes (cart_id, cart_version, owner_id, channel, version, address_ref,
                 address_version, shipping_option, rule_version, tax_policy, subtotal_minor,
                 discount_minor, shipping_minor, tax_minor, amount_minor, currency, methods,
                 created_at, expires_at)
             SELECT cart_id, cart_version, owner_id, channel, version + 1, address_ref,
                    address_version, shipping_option, rule_version, tax_policy, subtotal_minor,
                    discount_minor, shipping_minor, tax_minor, amount_minor, currency, methods,
                    statement_timestamp(), statement_timestamp() + interval '5 seconds'
             FROM quotes WHERE id = $1 RETURNING id
         ), items AS (
             INSERT INTO quote_items (quote_id, variant_id, quantity, unit_price_minor)
             SELECT short_quote.id, qi.variant_id, qi.quantity, qi.unit_price_minor
             FROM short_quote, quote_items qi WHERE qi.quote_id = $1
         )
         SELECT id FROM short_quote",
    )
    .bind(initial_quote.quote_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let short_quote = get_quote(&pool, &web.principal(), quote_id).await.unwrap();
    let click = button(&pool, &web, &short_quote, PaymentMethod::Link).await;

    let first = confirm_checkout(&pool, &web.principal(), click, 15)
        .await
        .unwrap();
    sqlx::query("UPDATE orders SET status = 'REVIEW_REQUIRED' WHERE id = $1")
        .bind(first.order_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "SELECT pg_sleep(GREATEST(0, extract(epoch FROM expires_at - clock_timestamp())))
         FROM confirmation_actions WHERE action_hash = sha256(uuid_send($1))",
    )
    .bind(click.action_ref)
    .execute(&pool)
    .await
    .unwrap();
    assert!(matches!(
        get_quote(&pool, &web.principal(), quote_id).await,
        Err(QuoteError::Expired)
    ));
    for (shopper, request) in [
        (&other, click),
        (
            &web,
            ConfirmCheckout {
                method: PaymentMethod::PromptpayQr,
                ..click
            },
        ),
        (
            &web,
            ConfirmCheckout {
                quote_version: click.quote_version + 1,
                ..click
            },
        ),
        (
            &web,
            ConfirmCheckout {
                action_ref: first.idempotency_key,
                ..click
            },
        ),
    ] {
        assert!(matches!(
            confirm_checkout(&pool, &shopper.principal(), request, 15).await,
            Err(CheckoutError::InvalidAction)
        ));
    }
    let replay = confirm_checkout(&pool, &web.principal(), click, 15)
        .await
        .unwrap();
    assert_eq!(replay.order_id, first.order_id);
    assert_eq!(replay.payment_intent_id, first.payment_intent_id);
    assert_eq!(replay.idempotency_key, first.idempotency_key);
    assert_eq!(replay.status, "REVIEW_REQUIRED");
    assert_eq!(checkout_counts(&pool).await, (1, 1, 1, 1, 1, 1, 1));
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_expired_first_click_and_a_changed_price_create_no_order(pool: PgPool) {
    let variant = seed(&pool).await;
    let web = shopper(&pool, ChannelBinding::Web).await;
    let quote = quote(&pool, &web, &[(variant, 1)]).await;
    let click = button(&pool, &web, &quote, PaymentMethod::Link).await;
    let expired = ConfirmCheckout {
        action_ref: Uuid::new_v4(),
        ..click
    };
    sqlx::query(
        "INSERT INTO confirmation_actions (
             action_hash, session_id, owner_id, channel, quote_id, quote_version, cart_id,
             cart_version, method, purpose, generation, created_at, expires_at
         )
         SELECT sha256(uuid_send($1)), session_id, owner_id, channel, quote_id, quote_version,
                cart_id, cart_version, method, purpose, generation,
                statement_timestamp() - interval '2 minutes', statement_timestamp() - interval '1 minute'
         FROM confirmation_actions WHERE action_hash = sha256(uuid_send($2))",
    )
    .bind(expired.action_ref)
    .bind(click.action_ref)
    .execute(&pool)
    .await
    .unwrap();
    assert!(matches!(
        confirm_checkout(&pool, &web.principal(), expired, 15).await,
        Err(CheckoutError::Expired)
    ));

    sqlx::query("UPDATE variants SET unit_price_minor = unit_price_minor + 100 WHERE id = $1")
        .bind(variant)
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        get_quote(&pool, &web.principal(), quote.quote_id).await,
        Err(QuoteError::Invalidated)
    ));
    assert!(matches!(
        confirm_checkout(&pool, &web.principal(), click, 15).await,
        Err(CheckoutError::Quote(QuoteError::Invalidated))
    ));
    assert_eq!(checkout_counts(&pool).await, (0, 0, 0, 0, 0, 0, 0));
    assert_eq!(stock(&pool, variant).await, (5, 0, 0));
}

#[sqlx::test(migrations = "../../migrations")]
async fn insufficient_stock_and_failed_outbox_write_roll_back_the_whole_cart(pool: PgPool) {
    let variant = seed(&pool).await;
    let other: Uuid = sqlx::query_scalar("SELECT id FROM variants WHERE sku = 'tee-ivory-m'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let web = shopper(&pool, ChannelBinding::Web).await;
    let quote = quote(&pool, &web, &[(variant, 1), (other, 1)]).await;
    let click = button(&pool, &web, &quote, PaymentMethod::Link).await;

    sqlx::query("UPDATE inventory SET available = 0 WHERE variant_id = $1")
        .bind(other)
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        confirm_checkout(&pool, &web.principal(), click, 15).await,
        Err(CheckoutError::OutOfStock)
    ));
    assert_eq!(stock(&pool, variant).await, (5, 0, 0));
    assert_eq!(checkout_counts(&pool).await, (0, 0, 0, 0, 0, 0, 0));

    sqlx::query("UPDATE inventory SET available = 5 WHERE variant_id = $1")
        .bind(other)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "ALTER TABLE outbox_jobs ADD CONSTRAINT test_block_create CHECK (kind <> 'create_payment')",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(matches!(
        confirm_checkout(&pool, &web.principal(), click, 15).await,
        Err(CheckoutError::Database(_))
    ));
    assert_eq!(stock(&pool, variant).await, (5, 0, 0));
    assert_eq!(stock(&pool, other).await, (5, 0, 0));
    assert_eq!(checkout_counts(&pool).await, (0, 0, 0, 0, 0, 0, 0));

    sqlx::query("ALTER TABLE outbox_jobs DROP CONSTRAINT test_block_create")
        .execute(&pool)
        .await
        .unwrap();
    confirm_checkout(&pool, &web.principal(), click, 15)
        .await
        .unwrap();
    assert_eq!(checkout_counts(&pool).await, (1, 2, 1, 2, 1, 1, 1));
}
