//! T025 — Shared transaction core acceptance tests across Website and LINE principals
//! (FR-001, FR-005, FR-006, FR-010, SC-002, SC-003, SC-004).
//!
//! Verifies the full shared core from catalog search -> cart -> quote -> confirmation ->
//! commit-before-MCP payment creation (real stdio `mcp-server`) -> settlement & reconciliation
//! across `WEB` (`LINK` & `PROMPTPAY_QR`) and `LINE` (`LINK`), with strict cross-principal
//! isolation and stock conservation.

use std::{
    path::PathBuf,
    time::{Duration as StdDuration, SystemTime},
};

use application::{
    cart::{CartError, get_cart, search_products, update_cart_item},
    checkout::{
        CheckoutError, ConfirmCheckout, PaymentMethod, confirm_checkout, issue_checkout_action,
    },
    identity::{ChannelBinding, Principal, Session, VerifiedIdentity},
    quote::{QuoteError, QuoteRequest, create_quote, get_quote},
    settlement::{
        EvidenceSource, MOCK_MODE, MOCK_PROVIDER, PaymentEvidence, ProviderOutcome,
        SettlementOutcome, apply_payment_evidence,
    },
};
use chrono::{DateTime, Duration, Utc};
use infrastructure::mock_payment::{MockPaymentProvider, test_support::Outcome};
use sqlx::{ConnectOptions, PgPool};
use tokio::sync::Barrier;
use uuid::Uuid;
use worker::{
    create_payment::{
        CreatePaymentConfig, CreatePaymentOutcome, McpPaymentGateway,
        process_next_create_payment_job,
    },
    reconcile::{ReconcileOutcome, reconcile_order},
};

const ORIGIN: &str = "https://mock-shop.example.invalid";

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
            expires_at: now + StdDuration::from_secs(600),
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

async fn seed_catalog(pool: &PgPool) {
    sqlx::raw_sql(include_str!("../../../seeds/mock.sql"))
        .execute(pool)
        .await
        .unwrap();
}

async fn new_shopper(pool: &PgPool, binding: ChannelBinding<'static>) -> Shopper {
    let owner = Uuid::new_v4();
    let (channel, destination, user_id) = match binding {
        ChannelBinding::Web => ("WEB", None, None),
        ChannelBinding::Line {
            destination,
            user_id,
        } => ("LINE", Some(destination), Some(user_id)),
    };

    let session_id: Uuid = sqlx::query_scalar(
        "INSERT INTO sessions
            (owner_id, channel, cookie_hash, line_destination, line_user_id, expires_at)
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

    let address_id: Uuid = sqlx::query_scalar(
        "INSERT INTO addresses
            (cart_id, owner_id, recipient, phone, address_line, postal_code, service_area)
         VALUES ($1, $2, 'Shopper', '0800000000', '1 Bangkok Rd', '10110', 'bangkok')
         RETURNING id",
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

fn db_url(pool: &PgPool) -> String {
    pool.connect_options().to_url_lossy().to_string()
}

fn mcp_server_bin() -> PathBuf {
    let mut path = std::env::current_exe().expect("current test executable");
    path.pop();
    if path.ends_with("deps") {
        path.pop();
    }
    path.push(format!("mcp-server{}", std::env::consts::EXE_SUFFIX));
    assert!(
        path.exists(),
        "mcp-server binary not found at {}",
        path.display()
    );
    path
}

async fn inventory(pool: &PgPool, variant_id: Uuid) -> (i32, i32, i32) {
    sqlx::query_as("SELECT available, reserved, sold FROM inventory WHERE variant_id = $1")
        .bind(variant_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn web_link_web_qr_and_line_link_complete_end_to_end_with_commit_before_mcp_evidence(
    pool: PgPool,
) {
    seed_catalog(&pool).await;

    // Seed 6 available so all three 2-item journeys (2 + 2 + 2 = 6) run against the same variant.
    let matches = search_products(&pool, "tee-black-m").await.unwrap();
    assert_eq!(matches.len(), 1);
    let variant_id = matches[0].variant_id;
    assert_eq!(matches[0].unit_price_minor, 10_000);
    assert_eq!(matches[0].available, 5);

    sqlx::query("UPDATE inventory SET available = 6, reserved = 0, sold = 0 WHERE variant_id = $1")
        .bind(variant_id)
        .execute(&pool)
        .await
        .unwrap();

    let gateway =
        McpPaymentGateway::new(pool.clone(), mcp_server_bin(), db_url(&pool), ORIGIN).unwrap();
    let config = CreatePaymentConfig::new(ORIGIN);
    let provider = MockPaymentProvider::new(pool.clone(), ORIGIN).unwrap();

    let journeys: &[(ChannelBinding<'static>, PaymentMethod)] = &[
        (ChannelBinding::Web, PaymentMethod::Link),
        (ChannelBinding::Web, PaymentMethod::PromptpayQr),
        (
            ChannelBinding::Line {
                destination: "U11111111111111111111111111111111",
                user_id: "Uaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            },
            PaymentMethod::Link,
        ),
    ];

    for (idx, (binding, method)) in journeys.iter().enumerate() {
        let shopper = new_shopper(&pool, *binding).await;
        let principal = shopper.principal();

        // Add 1 then update to 2 items as in quickstart.md.
        let v2 = update_cart_item(&pool, &principal, shopper.cart_id, variant_id, 1, 1)
            .await
            .unwrap();
        let v3 = update_cart_item(&pool, &principal, shopper.cart_id, variant_id, 2, v2)
            .await
            .unwrap();

        let quote = create_quote(
            &pool,
            &principal,
            QuoteRequest {
                cart_id: shopper.cart_id,
                cart_version: v3,
                address_id: shopper.address_id,
                shipping_option: "STANDARD",
                coupon: None,
            },
            10,
        )
        .await
        .unwrap();
        assert_eq!(quote.amount_minor, 21_500);
        assert_eq!(quote.currency, "THB");

        // LINE must offer ONLY LINK and reject PROMPTPAY_QR confirmation actions.
        if matches!(binding, ChannelBinding::Line { .. }) {
            assert_eq!(quote.methods, vec!["LINK".to_owned()]);
            assert!(matches!(
                issue_checkout_action(
                    &pool,
                    &principal,
                    quote.quote_id,
                    quote.version,
                    PaymentMethod::PromptpayQr,
                )
                .await,
                Err(CheckoutError::InvalidAction)
            ));
        } else {
            assert_eq!(
                quote.methods,
                vec!["LINK".to_owned(), "PROMPTPAY_QR".to_owned()]
            );
        }

        let action_ref =
            issue_checkout_action(&pool, &principal, quote.quote_id, quote.version, *method)
                .await
                .unwrap();

        let provider_before_commit: i64 =
            sqlx::query_scalar("SELECT count(*) FROM mock_provider_payments")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(provider_before_commit, idx as i64);

        let confirmed = confirm_checkout(
            &pool,
            &principal,
            ConfirmCheckout {
                quote_id: quote.quote_id,
                quote_version: quote.version,
                action_ref,
                method: *method,
            },
            15,
        )
        .await
        .unwrap();
        assert_eq!(confirmed.amount_minor, 21_500);
        assert_eq!(confirmed.status, "PENDING_PAYMENT");

        // Evidence: checkout committed BEFORE any MCP / provider call occurred.
        let provider_after_commit_before_worker: i64 =
            sqlx::query_scalar("SELECT count(*) FROM mock_provider_payments")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(provider_after_commit_before_worker, idx as i64);

        // Worker runs MCP over real stdio to create the payment artifact.
        let created_outcome = process_next_create_payment_job(&pool, &gateway, &config)
            .await
            .unwrap();
        let CreatePaymentOutcome::Recorded {
            provider_ref,
            status,
            recovered_via_inquiry,
            ..
        } = created_outcome
        else {
            panic!("expected Recorded, got {created_outcome:?}");
        };
        assert_eq!(status, "PENDING");
        assert!(!recovered_via_inquiry);

        // Verify commit timestamp strictly precedes or equals provider creation timestamp.
        let (order_committed_at, consent_at, outbox_at, provider_created_at, merchant_ref): (
            DateTime<Utc>,
            DateTime<Utc>,
            DateTime<Utc>,
            DateTime<Utc>,
            String,
        ) = sqlx::query_as(
            "SELECT o.created_at, c.confirmed_at, j.created_at, mp.created_at, i.merchant_ref
             FROM orders o
             JOIN consents c ON c.order_id = o.id
             JOIN payment_intents i ON i.order_id = o.id
             JOIN outbox_jobs j ON j.business_key = i.id::text AND j.kind = 'create_payment'
             JOIN mock_provider_payments mp ON mp.provider_ref = $2
             WHERE o.id = $1",
        )
        .bind(confirmed.order_id)
        .bind(provider_ref)
        .fetch_one(&pool)
        .await
        .unwrap();

        assert!(order_committed_at <= provider_created_at);
        assert!(consent_at <= provider_created_at);
        assert!(outbox_at <= provider_created_at);

        // Simulate verified payment success and settle (alternating direct settlement vs reconciler).
        let paid_at = provider_created_at + Duration::seconds(5);
        provider
            .record_outcome(&merchant_ref, Outcome::Succeeded, paid_at)
            .await
            .unwrap();

        if idx % 2 == 0 {
            let outcome = apply_payment_evidence(
                &pool,
                &PaymentEvidence {
                    source: EvidenceSource::Notification,
                    event_key: format!("evt-journey-{idx}"),
                    provider: MOCK_PROVIDER.into(),
                    mode: MOCK_MODE.into(),
                    merchant_ref: merchant_ref.clone(),
                    provider_ref: provider_ref.to_string(),
                    order_id: confirmed.order_id,
                    amount_minor: 21_500,
                    currency: "THB".into(),
                    outcome: ProviderOutcome::Succeeded,
                    paid_at: Some(paid_at),
                    observed_at: paid_at,
                },
            )
            .await
            .unwrap();
            assert!(matches!(outcome, SettlementOutcome::Settled { .. }));
        } else {
            let outcome = reconcile_order(
                &pool,
                &provider,
                confirmed.order_id,
                paid_at + Duration::minutes(20),
            )
            .await
            .unwrap();
            assert_eq!(outcome, ReconcileOutcome::Settled);
        }

        // Replaying the exact same confirmation button returns the existing PAID order & key.
        let replayed = confirm_checkout(
            &pool,
            &principal,
            ConfirmCheckout {
                quote_id: quote.quote_id,
                quote_version: quote.version,
                action_ref,
                method: *method,
            },
            15,
        )
        .await
        .unwrap();
        assert_eq!(replayed.order_id, confirmed.order_id);
        assert_eq!(replayed.payment_intent_id, confirmed.payment_intent_id);
        assert_eq!(replayed.idempotency_key, confirmed.idempotency_key);
        assert_eq!(replayed.status, "PAID");
    }

    // All 6 items moved cleanly to sold with 3 orders, 3 provider payments, and 3 settlements.
    assert_eq!(inventory(&pool, variant_id).await, (0, 0, 6));
    let counts: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM orders WHERE status = 'PAID'),
                (SELECT count(*) FROM mock_provider_payments),
                (SELECT count(*) FROM settlements),
                (SELECT count(*) FROM outbox_jobs WHERE kind = 'paid_notification')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counts, (3, 3, 3, 3));
}

#[sqlx::test(migrations = "../../migrations")]
async fn cross_channel_principals_cannot_read_mutate_or_confirm_each_others_resources(
    pool: PgPool,
) {
    seed_catalog(&pool).await;
    let variant_id: Uuid = sqlx::query_scalar("SELECT id FROM variants WHERE sku = 'tee-black-m'")
        .fetch_one(&pool)
        .await
        .unwrap();

    let web_buyer = new_shopper(&pool, ChannelBinding::Web).await;
    let line_buyer = new_shopper(
        &pool,
        ChannelBinding::Line {
            destination: "U11111111111111111111111111111111",
            user_id: "Ubbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        },
    )
    .await;
    let other_line_buyer = new_shopper(
        &pool,
        ChannelBinding::Line {
            destination: "U11111111111111111111111111111111",
            user_id: "Ucccccccccccccccccccccccccccccccc",
        },
    )
    .await;

    let web_p = web_buyer.principal();
    let line_p = line_buyer.principal();
    let other_line_p = other_line_buyer.principal();

    let web_v2 = update_cart_item(&pool, &web_p, web_buyer.cart_id, variant_id, 2, 1)
        .await
        .unwrap();
    let web_quote = create_quote(
        &pool,
        &web_p,
        QuoteRequest {
            cart_id: web_buyer.cart_id,
            cart_version: web_v2,
            address_id: web_buyer.address_id,
            shipping_option: "STANDARD",
            coupon: None,
        },
        10,
    )
    .await
    .unwrap();
    let web_action = issue_checkout_action(
        &pool,
        &web_p,
        web_quote.quote_id,
        web_quote.version,
        PaymentMethod::Link,
    )
    .await
    .unwrap();

    let line_v2 = update_cart_item(&pool, &line_p, line_buyer.cart_id, variant_id, 2, 1)
        .await
        .unwrap();
    let line_quote = create_quote(
        &pool,
        &line_p,
        QuoteRequest {
            cart_id: line_buyer.cart_id,
            cart_version: line_v2,
            address_id: line_buyer.address_id,
            shipping_option: "STANDARD",
            coupon: None,
        },
        10,
    )
    .await
    .unwrap();
    let line_action = issue_checkout_action(
        &pool,
        &line_p,
        line_quote.quote_id,
        line_quote.version,
        PaymentMethod::Link,
    )
    .await
    .unwrap();

    // Cross-channel & cross-user cart reads and writes must fail with NotFound.
    for (intruder, target_cart, target_version, target_address) in [
        (&line_p, web_buyer.cart_id, web_v2, web_buyer.address_id),
        (&web_p, line_buyer.cart_id, line_v2, line_buyer.address_id),
        (
            &other_line_p,
            line_buyer.cart_id,
            line_v2,
            line_buyer.address_id,
        ),
    ] {
        assert!(matches!(
            get_cart(&pool, intruder, target_cart).await,
            Err(CartError::NotFound)
        ));
        assert!(matches!(
            update_cart_item(&pool, intruder, target_cart, variant_id, 1, target_version).await,
            Err(CartError::NotFound)
        ));
        assert!(matches!(
            create_quote(
                &pool,
                intruder,
                QuoteRequest {
                    cart_id: target_cart,
                    cart_version: target_version,
                    address_id: target_address,
                    shipping_option: "STANDARD",
                    coupon: None,
                },
                10,
            )
            .await,
            Err(QuoteError::Cart(CartError::NotFound))
        ));
    }

    // Cross-principal quote reads and confirmation attempts must fail with zero side effects.
    for (intruder, quote_id, quote_version, action_ref) in [
        (&line_p, web_quote.quote_id, web_quote.version, web_action),
        (&web_p, line_quote.quote_id, line_quote.version, line_action),
        (
            &other_line_p,
            line_quote.quote_id,
            line_quote.version,
            line_action,
        ),
    ] {
        assert!(matches!(
            get_quote(&pool, intruder, quote_id).await,
            Err(QuoteError::NotFound)
        ));
        assert!(matches!(
            issue_checkout_action(
                &pool,
                intruder,
                quote_id,
                quote_version,
                PaymentMethod::Link
            )
            .await,
            Err(CheckoutError::InvalidAction)
        ));
        assert!(matches!(
            confirm_checkout(
                &pool,
                intruder,
                ConfirmCheckout {
                    quote_id,
                    quote_version,
                    action_ref,
                    method: PaymentMethod::Link,
                },
                15,
            )
            .await,
            Err(CheckoutError::InvalidAction)
        ));
    }

    // Wrong payment method against a valid LINK action is also rejected.
    assert!(matches!(
        confirm_checkout(
            &pool,
            &web_p,
            ConfirmCheckout {
                quote_id: web_quote.quote_id,
                quote_version: web_quote.version,
                action_ref: web_action,
                method: PaymentMethod::PromptpayQr,
            },
            15,
        )
        .await,
        Err(CheckoutError::InvalidAction)
    ));

    let side_effects: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM orders),
                (SELECT count(*) FROM inventory_reservations),
                (SELECT count(*) FROM outbox_jobs),
                (SELECT count(*) FROM mock_provider_payments)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(side_effects, (0, 0, 0, 0));
    assert_eq!(inventory(&pool, variant_id).await, (5, 0, 0));
}

#[sqlx::test(migrations = "../../migrations")]
async fn web_and_line_contend_on_last_stock_through_full_mcp_and_settlement_pipeline(pool: PgPool) {
    seed_catalog(&pool).await;
    let variant_id: Uuid = sqlx::query_scalar("SELECT id FROM variants WHERE sku = 'tee-black-m'")
        .fetch_one(&pool)
        .await
        .unwrap();

    // Only 2 units left: WEB and LINE both want 2 units.
    sqlx::query("UPDATE inventory SET available = 2, reserved = 0, sold = 0 WHERE variant_id = $1")
        .bind(variant_id)
        .execute(&pool)
        .await
        .unwrap();

    let web_buyer = new_shopper(&pool, ChannelBinding::Web).await;
    let line_buyer = new_shopper(
        &pool,
        ChannelBinding::Line {
            destination: "U11111111111111111111111111111111",
            user_id: "Udddddddddddddddddddddddddddddddd",
        },
    )
    .await;

    let web_p = web_buyer.principal();
    let line_p = line_buyer.principal();

    let web_v = update_cart_item(&pool, &web_p, web_buyer.cart_id, variant_id, 2, 1)
        .await
        .unwrap();
    let web_q = create_quote(
        &pool,
        &web_p,
        QuoteRequest {
            cart_id: web_buyer.cart_id,
            cart_version: web_v,
            address_id: web_buyer.address_id,
            shipping_option: "STANDARD",
            coupon: None,
        },
        10,
    )
    .await
    .unwrap();
    let web_act = issue_checkout_action(
        &pool,
        &web_p,
        web_q.quote_id,
        web_q.version,
        PaymentMethod::PromptpayQr,
    )
    .await
    .unwrap();

    let line_v = update_cart_item(&pool, &line_p, line_buyer.cart_id, variant_id, 2, 1)
        .await
        .unwrap();
    let line_q = create_quote(
        &pool,
        &line_p,
        QuoteRequest {
            cart_id: line_buyer.cart_id,
            cart_version: line_v,
            address_id: line_buyer.address_id,
            shipping_option: "STANDARD",
            coupon: None,
        },
        10,
    )
    .await
    .unwrap();
    let line_act = issue_checkout_action(
        &pool,
        &line_p,
        line_q.quote_id,
        line_q.version,
        PaymentMethod::Link,
    )
    .await
    .unwrap();

    let barrier = Barrier::new(2);
    let (web_res, line_res) = tokio::join!(
        async {
            barrier.wait().await;
            confirm_checkout(
                &pool,
                &web_p,
                ConfirmCheckout {
                    quote_id: web_q.quote_id,
                    quote_version: web_q.version,
                    action_ref: web_act,
                    method: PaymentMethod::PromptpayQr,
                },
                15,
            )
            .await
        },
        async {
            barrier.wait().await;
            confirm_checkout(
                &pool,
                &line_p,
                ConfirmCheckout {
                    quote_id: line_q.quote_id,
                    quote_version: line_q.version,
                    action_ref: line_act,
                    method: PaymentMethod::Link,
                },
                15,
            )
            .await
        },
    );

    let winner = match (web_res, line_res) {
        (Ok(win), Err(CheckoutError::OutOfStock)) | (Err(CheckoutError::OutOfStock), Ok(win)) => {
            win
        }
        other => panic!("expected one winner and one OutOfStock, got {other:?}"),
    };

    assert_eq!(inventory(&pool, variant_id).await, (0, 2, 0));

    // Only the winner's create_payment outbox job exists; loser generated no payment work.
    let gateway =
        McpPaymentGateway::new(pool.clone(), mcp_server_bin(), db_url(&pool), ORIGIN).unwrap();
    let config = CreatePaymentConfig::new(ORIGIN);
    let recorded = process_next_create_payment_job(&pool, &gateway, &config)
        .await
        .unwrap();
    let CreatePaymentOutcome::Recorded { provider_ref, .. } = recorded else {
        panic!("expected winner payment recorded, got {recorded:?}");
    };
    assert_eq!(
        process_next_create_payment_job(&pool, &gateway, &config)
            .await
            .unwrap(),
        CreatePaymentOutcome::NoJob
    );

    let merchant_ref: String =
        sqlx::query_scalar("SELECT merchant_ref FROM payment_intents WHERE id = $1")
            .bind(winner.payment_intent_id)
            .fetch_one(&pool)
            .await
            .unwrap();

    let provider = MockPaymentProvider::new(pool.clone(), ORIGIN).unwrap();
    let paid = provider
        .record_outcome(&merchant_ref, Outcome::Succeeded, Utc::now())
        .await
        .unwrap();

    let settled = apply_payment_evidence(
        &pool,
        &PaymentEvidence {
            source: EvidenceSource::Notification,
            event_key: "evt-contention-win".into(),
            provider: MOCK_PROVIDER.into(),
            mode: MOCK_MODE.into(),
            merchant_ref,
            provider_ref: provider_ref.to_string(),
            order_id: winner.order_id,
            amount_minor: 21_500,
            currency: "THB".into(),
            outcome: ProviderOutcome::Succeeded,
            paid_at: paid.paid_at,
            observed_at: Utc::now(),
        },
    )
    .await
    .unwrap();
    assert!(matches!(settled, SettlementOutcome::Settled { .. }));

    assert_eq!(inventory(&pool, variant_id).await, (0, 0, 2));
    let totals: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM orders),
                (SELECT count(*) FROM payment_intents),
                (SELECT count(*) FROM mock_provider_payments),
                (SELECT count(*) FROM settlements)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(totals, (1, 1, 1, 1));
}
