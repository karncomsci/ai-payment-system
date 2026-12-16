//! T051 — Cross-channel recovery, duplicate click/settlement, and 15-minute hold protection
//! tests (FR-006, FR-010, SC-003, E02, E13, E14, E20, E21, E22).

use std::{
    path::PathBuf,
    time::{Duration as StdDuration, SystemTime},
};

use application::{
    cart::update_cart_item,
    checkout::{
        CheckoutError, ConfirmCheckout, PaymentMethod, confirm_checkout, issue_checkout_action,
    },
    identity::{ChannelBinding, Principal, Session, VerifiedIdentity},
    quote::{QuoteRequest, create_quote},
    settlement::{
        EvidenceSource, MOCK_MODE, MOCK_PROVIDER, PaymentEvidence, ProviderOutcome,
        SettlementOutcome, apply_payment_evidence,
    },
};
use chrono::{DateTime, Duration, Utc};
use infrastructure::{
    jobs::{JobKind, claim_outbox_job_of_kind, recover_expired_leases},
    mock_payment::{
        CreateMockPayment, MockPayment, MockPaymentError, MockPaymentProvider,
        test_support::Outcome,
    },
};
use sqlx::{ConnectOptions, PgPool};
use tokio::sync::Barrier;
use uuid::Uuid;
use worker::{
    create_payment::{
        CreatePaymentConfig, CreatePaymentOutcome, CreatePaymentPayload, McpPaymentGateway,
        process_next_create_payment_job,
    },
    reconcile::{InquiryClient, ReconcileOutcome, reconcile_order},
};

const ORIGIN: &str = "https://mock-shop.example.invalid";

struct TimeoutInquiry;

impl InquiryClient for TimeoutInquiry {
    async fn inquire(
        &self,
        _merchant_ref: &str,
        _now: DateTime<Utc>,
    ) -> Result<Option<MockPayment>, MockPaymentError> {
        Err(MockPaymentError::Timeout)
    }
}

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

async fn new_shopper(pool: &PgPool, binding: ChannelBinding<'static>) -> Shopper {
    let owner = Uuid::new_v4();
    let (channel, dest, uid) = match binding {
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
    .bind(dest)
    .bind(uid)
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
         VALUES ($1, $2, 'Buyer', '0812345678', '1 Bangkok Rd', '10110', 'bangkok')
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

fn mcp_server_bin() -> PathBuf {
    let mut path = std::env::current_exe().unwrap();
    path.pop();
    if path.ends_with("deps") {
        path.pop();
    }
    path.push(format!("mcp-server{}", std::env::consts::EXE_SUFFIX));
    path
}

#[sqlx::test(migrations = "../../migrations")]
async fn all_three_paths_survive_duplicate_clicks_worker_restart_and_competing_settlements(
    pool: PgPool,
) {
    sqlx::raw_sql(include_str!("../../../seeds/mock.sql"))
        .execute(&pool)
        .await
        .unwrap();
    let variant_id: Uuid = sqlx::query_scalar("SELECT id FROM variants WHERE sku = 'tee-black-m'")
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE inventory SET available = 6, reserved = 0, sold = 0 WHERE variant_id = $1")
        .bind(variant_id)
        .execute(&pool)
        .await
        .unwrap();

    let db_url = pool.connect_options().to_url_lossy().to_string();
    let gateway = McpPaymentGateway::new(pool.clone(), mcp_server_bin(), db_url, ORIGIN).unwrap();
    let provider = MockPaymentProvider::new(pool.clone(), ORIGIN).unwrap();

    let paths: &[(ChannelBinding<'static>, PaymentMethod)] = &[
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

    for (idx, (binding, method)) in paths.iter().enumerate() {
        let buyer = new_shopper(&pool, *binding).await;
        let p = buyer.principal();
        let v2 = update_cart_item(&pool, &p, buyer.cart_id, variant_id, 2, 1)
            .await
            .unwrap();
        let quote = create_quote(
            &pool,
            &p,
            QuoteRequest {
                cart_id: buyer.cart_id,
                cart_version: v2,
                address_id: buyer.address_id,
                shipping_option: "STANDARD",
                coupon: None,
            },
            10,
        )
        .await
        .unwrap();
        let action_ref = issue_checkout_action(&pool, &p, quote.quote_id, quote.version, *method)
            .await
            .unwrap();

        // Duplicate concurrent confirmation clicks -> same order, intent, key.
        let req = ConfirmCheckout {
            quote_id: quote.quote_id,
            quote_version: quote.version,
            action_ref,
            method: *method,
        };
        let b = Barrier::new(2);
        let (c1, c2) = tokio::join!(
            async {
                b.wait().await;
                confirm_checkout(&pool, &p, req, 15).await.unwrap()
            },
            async {
                b.wait().await;
                confirm_checkout(&pool, &p, req, 15).await.unwrap()
            },
        );
        assert_eq!(c1.order_id, c2.order_id);
        assert_eq!(c1.payment_intent_id, c2.payment_intent_id);
        assert_eq!(c1.idempotency_key, c2.idempotency_key);

        // Simulate worker crash AFTER provider accepted, then restart & recover via inquiry.
        let claimed = claim_outbox_job_of_kind::<CreatePaymentPayload>(
            &pool,
            JobKind::CreatePayment,
            Duration::seconds(30),
            5,
        )
        .await
        .unwrap()
        .unwrap();
        let (merchant_ref, deadline): (String, DateTime<Utc>) = sqlx::query_as(
            "SELECT i.merchant_ref, min(r.original_deadline)
             FROM payment_intents i
             JOIN inventory_reservations r ON r.order_id = i.order_id
             WHERE i.id = $1
             GROUP BY i.merchant_ref",
        )
        .bind(c1.payment_intent_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let accepted = provider
            .create(
                &CreateMockPayment {
                    merchant_ref: &merchant_ref,
                    idempotency_key: c1.idempotency_key,
                    order_id: c1.order_id,
                    amount_minor: 21_500,
                    currency: "THB",
                    method: *method,
                    expires_at: deadline,
                },
                Utc::now(),
            )
            .await
            .unwrap();

        sqlx::query(
            "UPDATE outbox_jobs SET lease_until = statement_timestamp() - interval '1 second' WHERE id = $1",
        )
        .bind(claimed.id)
        .execute(&pool)
        .await
        .unwrap();
        recover_expired_leases(&pool, "outbox_jobs").await.unwrap();

        let recovered =
            process_next_create_payment_job(&pool, &gateway, &CreatePaymentConfig::new(ORIGIN))
                .await
                .unwrap();
        assert_eq!(
            recovered,
            CreatePaymentOutcome::Recorded {
                attempt_id: sqlx::query_scalar(
                    "SELECT id FROM payment_attempts WHERE order_id = $1"
                )
                .bind(c1.order_id)
                .fetch_one(&pool)
                .await
                .unwrap(),
                provider_ref: accepted.provider_ref,
                status: "PENDING".into(),
                recovered_via_inquiry: true,
            }
        );

        // Competing notification + inquiry settlement race -> 1 settlement, 1 paid outbox.
        let paid_at = deadline - Duration::minutes(5);
        provider
            .record_outcome(&merchant_ref, Outcome::Succeeded, paid_at)
            .await
            .unwrap();
        let ev_notif = PaymentEvidence {
            source: EvidenceSource::Notification,
            event_key: format!("evt-cross-notif-{idx}"),
            provider: MOCK_PROVIDER.into(),
            mode: MOCK_MODE.into(),
            merchant_ref: merchant_ref.clone(),
            provider_ref: accepted.provider_ref.to_string(),
            order_id: c1.order_id,
            amount_minor: 21_500,
            currency: "THB".into(),
            outcome: ProviderOutcome::Succeeded,
            paid_at: Some(paid_at),
            observed_at: paid_at,
        };
        let ev_inq = PaymentEvidence {
            source: EvidenceSource::Inquiry,
            event_key: format!("evt-cross-inq-{idx}"),
            ..ev_notif.clone()
        };

        let settle_b = Barrier::new(2);
        let (s1, s2) = tokio::join!(
            async {
                settle_b.wait().await;
                apply_payment_evidence(&pool, &ev_notif).await.unwrap()
            },
            async {
                settle_b.wait().await;
                apply_payment_evidence(&pool, &ev_inq).await.unwrap()
            },
        );
        assert_eq!(
            [&s1, &s2]
                .iter()
                .filter(|r| matches!(r, SettlementOutcome::Settled { .. }))
                .count(),
            1
        );

        // Stale FAILED event cannot downgrade PAID.
        let mut stale_fail = ev_notif;
        stale_fail.event_key = format!("evt-cross-stale-fail-{idx}");
        stale_fail.outcome = ProviderOutcome::Failed;
        stale_fail.paid_at = None;
        assert_eq!(
            apply_payment_evidence(&pool, &stale_fail).await.unwrap(),
            SettlementOutcome::IgnoredStale {
                order_id: c1.order_id,
                order_status: "PAID".into(),
            }
        );
    }

    let totals: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM orders WHERE status = 'PAID'),
                (SELECT count(*) FROM mock_provider_payments),
                (SELECT count(*) FROM settlements),
                (SELECT count(*) FROM outbox_jobs WHERE kind = 'paid_notification')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(totals, (3, 3, 3, 3));

    let inv: (i32, i32, i32) =
        sqlx::query_as("SELECT available, reserved, sold FROM inventory WHERE variant_id = $1")
            .bind(variant_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(inv, (0, 0, 6));
}

#[sqlx::test(migrations = "../../migrations")]
async fn other_channel_cannot_oversell_during_15_min_unknown_extension_or_review_required(
    pool: PgPool,
) {
    sqlx::raw_sql(include_str!("../../../seeds/mock.sql"))
        .execute(&pool)
        .await
        .unwrap();
    let variant_id: Uuid = sqlx::query_scalar("SELECT id FROM variants WHERE sku = 'tee-black-m'")
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE inventory SET available = 2, reserved = 0, sold = 0 WHERE variant_id = $1")
        .bind(variant_id)
        .execute(&pool)
        .await
        .unwrap();

    // Both WEB and LINE prepare quotes for 2 items before WEB confirms.
    let web = new_shopper(&pool, ChannelBinding::Web).await;
    let line = new_shopper(
        &pool,
        ChannelBinding::Line {
            destination: "U11111111111111111111111111111111",
            user_id: "Ubbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        },
    )
    .await;

    let web_p = web.principal();
    let line_p = line.principal();

    let web_v = update_cart_item(&pool, &web_p, web.cart_id, variant_id, 2, 1)
        .await
        .unwrap();
    let web_q = create_quote(
        &pool,
        &web_p,
        QuoteRequest {
            cart_id: web.cart_id,
            cart_version: web_v,
            address_id: web.address_id,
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
        PaymentMethod::Link,
    )
    .await
    .unwrap();

    let line_v = update_cart_item(&pool, &line_p, line.cart_id, variant_id, 2, 1)
        .await
        .unwrap();
    let line_q = create_quote(
        &pool,
        &line_p,
        QuoteRequest {
            cart_id: line.cart_id,
            cart_version: line_v,
            address_id: line.address_id,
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

    // WEB confirms -> reserves all 2 units.
    let confirmed = confirm_checkout(
        &pool,
        &web_p,
        ConfirmCheckout {
            quote_id: web_q.quote_id,
            quote_version: web_q.version,
            action_ref: web_act,
            method: PaymentMethod::Link,
        },
        15,
    )
    .await
    .unwrap();

    let (merchant_ref, original_deadline): (String, DateTime<Utc>) = sqlx::query_as(
        "SELECT i.merchant_ref, min(r.original_deadline)
         FROM payment_intents i
         JOIN inventory_reservations r ON r.order_id = i.order_id
         WHERE i.id = $1
         GROUP BY i.merchant_ref",
    )
    .bind(confirmed.payment_intent_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let provider = MockPaymentProvider::new(pool.clone(), ORIGIN).unwrap();
    provider
        .create(
            &CreateMockPayment {
                merchant_ref: &merchant_ref,
                idempotency_key: confirmed.idempotency_key,
                order_id: confirmed.order_id,
                amount_minor: 21_500,
                currency: "THB",
                method: PaymentMethod::Link,
                expires_at: original_deadline,
            },
            Utc::now(),
        )
        .await
        .unwrap();

    // At 14:00 (original_deadline): inquiry times out -> UNKNOWN, extended once by 15 min.
    let t1400 = original_deadline;
    let t1415 = t1400 + Duration::minutes(15);
    assert_eq!(
        reconcile_order(&pool, &TimeoutInquiry, confirmed.order_id, t1400)
            .await
            .unwrap(),
        ReconcileOutcome::ExtendedOnce { hold_until: t1415 }
    );

    // During 15-min extension: LINE tries to buy -> OutOfStock!
    assert!(matches!(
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
        .await,
        Err(CheckoutError::OutOfStock)
    ));

    // At 14:15: still UNKNOWN -> REVIEW_REQUIRED, stock stays HELD.
    assert_eq!(
        reconcile_order(&pool, &TimeoutInquiry, confirmed.order_id, t1415)
            .await
            .unwrap(),
        ReconcileOutcome::EscalatedToReview
    );

    // While REVIEW_REQUIRED: LINE still cannot oversell!
    assert!(matches!(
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
        .await,
        Err(CheckoutError::OutOfStock)
    ));

    // Late payment AFTER expiry (14:02) -> stays REVIEW_REQUIRED, stock remains HELD.
    provider
        .record_outcome(
            &merchant_ref,
            Outcome::Succeeded,
            t1400 + Duration::minutes(2),
        )
        .await
        .unwrap();
    assert_eq!(
        reconcile_order(
            &pool,
            &provider,
            confirmed.order_id,
            t1415 + Duration::minutes(5)
        )
        .await
        .unwrap(),
        ReconcileOutcome::EscalatedToReview
    );
    let inv: (i32, i32, i32) =
        sqlx::query_as("SELECT available, reserved, sold FROM inventory WHERE variant_id = $1")
            .bind(variant_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(inv, (0, 2, 0));
}
