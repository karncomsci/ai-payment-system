//! T015 / T024 — Payment lifecycle & reconciliation tests with controlled clock
//! (FR-009, FR-010, E11–E15, E20–E22).
//!
//! Exercises the real `application::checkout`, `application::settlement`,
//! `infrastructure::mock_payment`, and `worker::reconcile` services against PostgreSQL.

use std::time::{Duration as StdDuration, SystemTime};

use application::{
    cart::update_cart_item,
    checkout::{ConfirmCheckout, PaymentMethod, confirm_checkout, issue_checkout_action},
    identity::{ChannelBinding, Session, VerifiedIdentity},
    quote::{QuoteRequest, create_quote},
    settlement::{
        AnomalyReason, EvidenceSource, MOCK_MODE, MOCK_PROVIDER, PaymentEvidence, ProviderOutcome,
        SettlementOutcome, apply_payment_evidence,
    },
};
use chrono::{DateTime, Duration, Utc};
use infrastructure::mock_payment::{
    CreateMockPayment, MockPayment, MockPaymentError, MockPaymentProvider, MockPaymentStatus,
    test_support::Outcome,
};
use serde_json::json;
use sqlx::PgPool;
use tokio::sync::Barrier;
use uuid::Uuid;
use worker::reconcile::{InquiryClient, ReconcileOutcome, reconcile_due_orders, reconcile_order};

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

struct SeededOrder {
    order_id: Uuid,
    attempt_id: Uuid,
    variant_id: Uuid,
    merchant_ref: String,
    provider_ref: Uuid,
    created_at: DateTime<Utc>,
    original_deadline: DateTime<Utc>,
}

async fn seed_catalog(pool: &PgPool) {
    sqlx::raw_sql(include_str!("../../../seeds/mock.sql"))
        .execute(pool)
        .await
        .unwrap();
}

async fn create_pending_order(pool: &PgPool) -> SeededOrder {
    let variant_id: Uuid = sqlx::query_scalar("SELECT id FROM variants WHERE sku = 'tee-black-m'")
        .fetch_one(pool)
        .await
        .unwrap();
    let owner = Uuid::new_v4();
    let session_id: Uuid = sqlx::query_scalar(
        "INSERT INTO sessions (owner_id, channel, cookie_hash, expires_at)
         VALUES ($1, 'WEB', sha256(uuid_send($1)), now() + interval '1 hour') RETURNING id",
    )
    .bind(owner)
    .fetch_one(pool)
    .await
    .unwrap();
    let cart_id: Uuid = sqlx::query_scalar(
        "INSERT INTO carts (session_id, owner_id, channel) VALUES ($1, $2, 'WEB') RETURNING id",
    )
    .bind(session_id)
    .bind(owner)
    .fetch_one(pool)
    .await
    .unwrap();
    let address_id: Uuid = sqlx::query_scalar(
        "INSERT INTO addresses (cart_id, owner_id, recipient, phone, address_line, postal_code, service_area)
         VALUES ($1, $2, 'Buyer', '0800000000', '1 Test Rd', '10110', 'bangkok') RETURNING id",
    )
    .bind(cart_id)
    .bind(owner)
    .fetch_one(pool)
    .await
    .unwrap();

    let session_str = session_id.to_string();
    let owner_str = owner.to_string();
    let now = SystemTime::now();
    let buyer = Session {
        id: &session_str,
        owner_id: &owner_str,
        binding: ChannelBinding::Web,
        expires_at: now + StdDuration::from_secs(600),
    };
    let principal = buyer
        .authorize(
            VerifiedIdentity {
                session_id: &session_str,
                binding: ChannelBinding::Web,
            },
            now,
        )
        .unwrap();

    let version = update_cart_item(pool, &principal, cart_id, variant_id, 2, 1)
        .await
        .unwrap();
    let quote = create_quote(
        pool,
        &principal,
        QuoteRequest {
            cart_id,
            cart_version: version,
            address_id,
            shipping_option: "STANDARD",
            coupon: None,
        },
        10,
    )
    .await
    .unwrap();
    let action_ref = issue_checkout_action(
        pool,
        &principal,
        quote.quote_id,
        quote.version,
        PaymentMethod::Link,
    )
    .await
    .unwrap();
    let confirmed = confirm_checkout(
        pool,
        &principal,
        ConfirmCheckout {
            quote_id: quote.quote_id,
            quote_version: quote.version,
            action_ref,
            method: PaymentMethod::Link,
        },
        15,
    )
    .await
    .unwrap();

    let (attempt_id, merchant_ref, created_at, original_deadline): (
        Uuid,
        String,
        DateTime<Utc>,
        DateTime<Utc>,
    ) = sqlx::query_as(
        "SELECT p.id, i.merchant_ref, p.created_at, min(r.original_deadline)
         FROM payment_intents i
         JOIN payment_attempts p ON p.intent_id = i.id
         JOIN inventory_reservations r ON r.order_id = i.order_id
         WHERE i.id = $1
         GROUP BY p.id, i.merchant_ref, p.created_at",
    )
    .bind(confirmed.payment_intent_id)
    .fetch_one(pool)
    .await
    .unwrap();

    let provider = MockPaymentProvider::new(pool.clone(), ORIGIN).unwrap();
    let created = provider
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
            created_at,
        )
        .await
        .unwrap();

    sqlx::query(
        "UPDATE payment_attempts
         SET status = 'PENDING',
             provider_ref = $1,
             artifact = $2,
             expiry = $3,
             verified_at = GREATEST(statement_timestamp(), created_at)
         WHERE id = $4",
    )
    .bind(created.provider_ref.to_string())
    .bind(json!({
        "checkout_url": format!(
            "{ORIGIN}/mock/checkout?order_id={}&checkout_ref={}",
            confirmed.order_id, created.provider_ref
        )
    }))
    .bind(original_deadline)
    .bind(attempt_id)
    .execute(pool)
    .await
    .unwrap();

    SeededOrder {
        order_id: confirmed.order_id,
        attempt_id,
        variant_id,
        merchant_ref,
        provider_ref: created.provider_ref,
        created_at,
        original_deadline,
    }
}

async fn order_status(pool: &PgPool, order_id: Uuid) -> String {
    sqlx::query_scalar("SELECT status FROM orders WHERE id = $1")
        .bind(order_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn inventory(pool: &PgPool, variant_id: Uuid) -> (i32, i32, i32) {
    sqlx::query_as("SELECT available, reserved, sold FROM inventory WHERE variant_id = $1")
        .bind(variant_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn reservation_state(
    pool: &PgPool,
    order_id: Uuid,
    variant_id: Uuid,
) -> (String, DateTime<Utc>, DateTime<Utc>, Option<DateTime<Utc>>) {
    sqlx::query_as(
        "SELECT state, original_deadline, hold_until, extended_at
         FROM inventory_reservations
         WHERE order_id = $1 AND variant_id = $2",
    )
    .bind(order_id)
    .bind(variant_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

// ---------------------------------------------------------------------------
// T1 — Competing inquiry vs duplicate notification settle exactly once (E13)
// ---------------------------------------------------------------------------
#[sqlx::test(migrations = "../../migrations")]
async fn competing_inquiry_and_duplicate_success_settle_once(pool: PgPool) {
    seed_catalog(&pool).await;
    let order = create_pending_order(&pool).await;
    let paid_at = order.original_deadline - Duration::minutes(5);

    let notif = PaymentEvidence {
        source: EvidenceSource::Notification,
        event_key: "evt-notif-1".into(),
        provider: MOCK_PROVIDER.into(),
        mode: MOCK_MODE.into(),
        merchant_ref: order.merchant_ref.clone(),
        provider_ref: order.provider_ref.to_string(),
        order_id: order.order_id,
        amount_minor: 21_500,
        currency: "THB".into(),
        outcome: ProviderOutcome::Succeeded,
        paid_at: Some(paid_at),
        observed_at: paid_at,
    };
    let inquiry = PaymentEvidence {
        source: EvidenceSource::Inquiry,
        event_key: "evt-inquiry-1".into(),
        ..notif.clone()
    };

    let barrier = Barrier::new(2);
    let (r1, r2) = tokio::join!(
        async {
            barrier.wait().await;
            apply_payment_evidence(&pool, &notif).await.unwrap()
        },
        async {
            barrier.wait().await;
            apply_payment_evidence(&pool, &inquiry).await.unwrap()
        },
    );

    assert_eq!(
        [&r1, &r2]
            .iter()
            .filter(|r| matches!(r, SettlementOutcome::Settled { .. }))
            .count(),
        1
    );
    assert_eq!(
        [&r1, &r2]
            .iter()
            .filter(|r| matches!(r, SettlementOutcome::AlreadyPaid))
            .count(),
        1
    );
    assert_eq!(
        apply_payment_evidence(&pool, &notif).await.unwrap(),
        SettlementOutcome::DuplicateEvent
    );

    let settlements: i64 =
        sqlx::query_scalar("SELECT count(*) FROM settlements WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let paid_outbox: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox_jobs WHERE kind = 'paid_notification' AND business_key = $1",
    )
    .bind(order.order_id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(settlements, 1);
    assert_eq!(paid_outbox, 1);
    assert_eq!(order_status(&pool, order.order_id).await, "PAID");
    assert_eq!(inventory(&pool, order.variant_id).await, (3, 0, 2));
}

// ---------------------------------------------------------------------------
// T2 — Unverified slip, wrong amount, and out-of-order stale events (E12, E14, E15)
// ---------------------------------------------------------------------------
#[sqlx::test(migrations = "../../migrations")]
async fn unverified_slip_wrong_amount_and_out_of_order_events(pool: PgPool) {
    seed_catalog(&pool).await;
    let order = create_pending_order(&pool).await;
    let paid_at = order.original_deadline - Duration::minutes(5);

    // Unverified slip/redirect cannot settle.
    let slip = PaymentEvidence {
        source: EvidenceSource::Notification,
        event_key: "evt-slip".into(),
        provider: "client_redirect".into(),
        mode: MOCK_MODE.into(),
        merchant_ref: order.merchant_ref.clone(),
        provider_ref: order.provider_ref.to_string(),
        order_id: order.order_id,
        amount_minor: 21_500,
        currency: "THB".into(),
        outcome: ProviderOutcome::Succeeded,
        paid_at: Some(paid_at),
        observed_at: paid_at,
    };
    assert!(matches!(
        apply_payment_evidence(&pool, &slip).await.unwrap(),
        SettlementOutcome::Rejected { .. }
    ));
    assert_eq!(order_status(&pool, order.order_id).await, "PENDING_PAYMENT");

    // Wrong amount (1 satang off) routes to REVIEW_REQUIRED and keeps stock HELD.
    let wrong_amount = PaymentEvidence {
        provider: MOCK_PROVIDER.into(),
        event_key: "evt-wrong-amt".into(),
        amount_minor: 21_499,
        ..slip
    };
    assert_eq!(
        apply_payment_evidence(&pool, &wrong_amount).await.unwrap(),
        SettlementOutcome::ReviewRequired {
            order_id: order.order_id,
            reason: AnomalyReason::AmountMismatch,
        }
    );
    assert_eq!(order_status(&pool, order.order_id).await, "REVIEW_REQUIRED");
    assert_eq!(inventory(&pool, order.variant_id).await, (3, 2, 0));

    // Valid on-time settlement succeeds, then out-of-order FAILED cannot downgrade PAID.
    let valid = PaymentEvidence {
        event_key: "evt-valid".into(),
        amount_minor: 21_500,
        ..wrong_amount
    };
    assert!(matches!(
        apply_payment_evidence(&pool, &valid).await.unwrap(),
        SettlementOutcome::Settled { .. }
    ));

    let stale_failed = PaymentEvidence {
        event_key: "evt-stale-fail".into(),
        outcome: ProviderOutcome::Failed,
        paid_at: None,
        ..valid
    };
    assert_eq!(
        apply_payment_evidence(&pool, &stale_failed).await.unwrap(),
        SettlementOutcome::IgnoredStale {
            order_id: order.order_id,
            order_status: "PAID".into(),
        }
    );
    assert_eq!(order_status(&pool, order.order_id).await, "PAID");
    assert_eq!(inventory(&pool, order.variant_id).await, (3, 0, 2));
}

// ---------------------------------------------------------------------------
// T3 — At 14:00 UNKNOWN extends hold ONCE by 15 min without extending artifact (E20)
// ---------------------------------------------------------------------------
#[sqlx::test(migrations = "../../migrations")]
async fn unknown_at_1400_extends_once_15_min_without_extending_artifact(pool: PgPool) {
    seed_catalog(&pool).await;
    let order = create_pending_order(&pool).await;

    // Controlled clock: t1400 = original_deadline, t1405 = +5m, t1415 = +15m.
    let t1400 = order.original_deadline;
    let t1405 = t1400 + Duration::minutes(5);
    let t1415 = t1400 + Duration::minutes(15);

    // At 14:00, inquiry times out -> UNKNOWN, hold_until extended ONCE to 14:15.
    let outcome = reconcile_order(&pool, &TimeoutInquiry, order.order_id, t1400)
        .await
        .unwrap();
    assert_eq!(
        outcome,
        ReconcileOutcome::ExtendedOnce { hold_until: t1415 }
    );

    let (res_state, orig, hold_until, extended_at) =
        reservation_state(&pool, order.order_id, order.variant_id).await;
    assert_eq!(res_state, "HELD");
    assert_eq!(orig, t1400);
    assert_eq!(hold_until, t1415);
    assert_eq!(extended_at, Some(t1400));

    // Attempt becomes UNKNOWN, artifact cleared, and payment_attempts.expiry NEVER extended.
    let (attempt_status, attempt_expiry, attempt_artifact): (
        String,
        Option<DateTime<Utc>>,
        Option<serde_json::Value>,
    ) = sqlx::query_as("SELECT status, expiry, artifact FROM payment_attempts WHERE id = $1")
        .bind(order.attempt_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(attempt_status, "UNKNOWN");
    assert_eq!(attempt_expiry, Some(t1400));
    assert!(attempt_artifact.is_none());

    // Running again at 14:05 does NOT extend hold_until a second time.
    let second = reconcile_order(&pool, &TimeoutInquiry, order.order_id, t1405)
        .await
        .unwrap();
    assert_eq!(second, ReconcileOutcome::UnknownWaiting);

    let (_, _, hold_after, ext_after) =
        reservation_state(&pool, order.order_id, order.variant_id).await;
    assert_eq!(hold_after, t1415);
    assert_eq!(ext_after, Some(t1400));
    assert_eq!(order_status(&pool, order.order_id).await, "PENDING_PAYMENT");
    assert_eq!(inventory(&pool, order.variant_id).await, (3, 2, 0));
}

// ---------------------------------------------------------------------------
// T4 — At 14:15 or after worker restart past 14:15 -> REVIEW_REQUIRED, stock HELD (E21)
// ---------------------------------------------------------------------------
#[sqlx::test(migrations = "../../migrations")]
async fn unknown_at_1415_and_restart_after_deadline_escalate_to_review(pool: PgPool) {
    seed_catalog(&pool).await;

    // Case A: Extended at 14:00, still UNKNOWN at 14:15 -> REVIEW_REQUIRED, stock HELD.
    let order_a = create_pending_order(&pool).await;
    let t1400 = order_a.original_deadline;
    let t1415 = t1400 + Duration::minutes(15);

    assert_eq!(
        reconcile_order(&pool, &TimeoutInquiry, order_a.order_id, t1400)
            .await
            .unwrap(),
        ReconcileOutcome::ExtendedOnce { hold_until: t1415 }
    );
    assert_eq!(
        reconcile_order(&pool, &TimeoutInquiry, order_a.order_id, t1415)
            .await
            .unwrap(),
        ReconcileOutcome::EscalatedToReview
    );
    assert_eq!(
        order_status(&pool, order_a.order_id).await,
        "REVIEW_REQUIRED"
    );
    let (res_state, _, _, _) = reservation_state(&pool, order_a.order_id, order_a.variant_id).await;
    assert_eq!(res_state, "HELD");
    assert_eq!(inventory(&pool, order_a.variant_id).await, (3, 2, 0));

    // Reset stock for Case B.
    sqlx::query("UPDATE inventory SET available = 5, reserved = 0, sold = 0")
        .execute(&pool)
        .await
        .unwrap();

    // Case B: Worker was down across 14:00..14:15 and restarts at 14:20 -> directly REVIEW_REQUIRED.
    let order_b = create_pending_order(&pool).await;
    let t1420 = order_b.original_deadline + Duration::minutes(20);
    let due = reconcile_due_orders(&pool, &TimeoutInquiry, t1420, 10)
        .await
        .unwrap();
    assert!(
        due.iter()
            .any(|(id, out)| *id == order_b.order_id && *out == ReconcileOutcome::EscalatedToReview)
    );
    assert_eq!(
        order_status(&pool, order_b.order_id).await,
        "REVIEW_REQUIRED"
    );
    let (res_state, _, _, ext) =
        reservation_state(&pool, order_b.order_id, order_b.variant_id).await;
    assert_eq!(res_state, "HELD");
    assert!(ext.is_none());
    assert_eq!(inventory(&pool, order_b.variant_id).await, (3, 2, 0));
}

// ---------------------------------------------------------------------------
// T5 — Late-arriving proof of on-time payment settles once; paid-after-expiry stays REVIEW (E22)
// ---------------------------------------------------------------------------
#[sqlx::test(migrations = "../../migrations")]
async fn late_proof_of_ontime_payment_settles_once_while_paid_after_expiry_stays_review(
    pool: PgPool,
) {
    seed_catalog(&pool).await;
    let provider = MockPaymentProvider::new(pool.clone(), ORIGIN).unwrap();

    // Case A: On-time payment (13:58) proven after 14:15 escalation -> settles once!
    let order_a = create_pending_order(&pool).await;
    let t1400 = order_a.original_deadline;
    let t1415 = t1400 + Duration::minutes(15);
    let t1420 = t1400 + Duration::minutes(20);

    assert_eq!(
        reconcile_order(&pool, &TimeoutInquiry, order_a.order_id, t1415)
            .await
            .unwrap(),
        ReconcileOutcome::EscalatedToReview
    );
    provider
        .record_outcome(
            &order_a.merchant_ref,
            Outcome::Succeeded,
            t1400 - Duration::minutes(2),
        )
        .await
        .unwrap();

    assert_eq!(
        reconcile_order(&pool, &provider, order_a.order_id, t1420)
            .await
            .unwrap(),
        ReconcileOutcome::Settled
    );
    assert_eq!(order_status(&pool, order_a.order_id).await, "PAID");
    assert_eq!(inventory(&pool, order_a.variant_id).await, (3, 0, 2));
    // Re-running reconcile is a no-op.
    assert_eq!(
        reconcile_order(&pool, &provider, order_a.order_id, t1420)
            .await
            .unwrap(),
        ReconcileOutcome::NoAction
    );

    // Reset stock for Case B.
    sqlx::query("UPDATE inventory SET available = 5, reserved = 0, sold = 0")
        .execute(&pool)
        .await
        .unwrap();

    // Case B: Payment actually happened AFTER 14:00 (at 14:02) -> stays REVIEW_REQUIRED, stock HELD.
    let order_b = create_pending_order(&pool).await;
    let b1400 = order_b.original_deadline;
    provider
        .record_outcome(
            &order_b.merchant_ref,
            Outcome::Succeeded,
            b1400 + Duration::minutes(2),
        )
        .await
        .unwrap();

    assert_eq!(
        reconcile_order(
            &pool,
            &provider,
            order_b.order_id,
            b1400 + Duration::minutes(3)
        )
        .await
        .unwrap(),
        ReconcileOutcome::EscalatedToReview
    );
    assert_eq!(
        order_status(&pool, order_b.order_id).await,
        "REVIEW_REQUIRED"
    );
    assert_eq!(inventory(&pool, order_b.variant_id).await, (3, 2, 0));
    let settlements_b: i64 =
        sqlx::query_scalar("SELECT count(*) FROM settlements WHERE order_id = $1")
            .bind(order_b.order_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(settlements_b, 0);
}

// ---------------------------------------------------------------------------
// T6 — Confirmed non-payable (EXPIRED/FAILED) releases HELD stock exactly once (E22)
// ---------------------------------------------------------------------------
#[sqlx::test(migrations = "../../migrations")]
async fn confirmed_non_payable_releases_stock_exactly_once(pool: PgPool) {
    seed_catalog(&pool).await;
    let provider = MockPaymentProvider::new(pool.clone(), ORIGIN).unwrap();
    let order = create_pending_order(&pool).await;
    assert_eq!(inventory(&pool, order.variant_id).await, (3, 2, 0));

    let t1400 = order.original_deadline;
    let t1415 = t1400 + Duration::minutes(15);
    let t1420 = t1400 + Duration::minutes(20);

    // Escalate to REVIEW_REQUIRED while provider is unreachable.
    assert_eq!(
        reconcile_order(&pool, &TimeoutInquiry, order.order_id, t1415)
            .await
            .unwrap(),
        ReconcileOutcome::EscalatedToReview
    );
    assert_eq!(inventory(&pool, order.variant_id).await, (3, 2, 0));

    // Provider comes back at 14:20 confirming EXPIRED (no payment occurred).
    let inquired = provider
        .inquire(&order.merchant_ref, t1420)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(inquired.status, MockPaymentStatus::Expired);

    assert_eq!(
        reconcile_order(&pool, &provider, order.order_id, t1420)
            .await
            .unwrap(),
        ReconcileOutcome::Released
    );
    assert_eq!(order_status(&pool, order.order_id).await, "CANCELLED");
    let (res_state, _, _, _) = reservation_state(&pool, order.order_id, order.variant_id).await;
    assert_eq!(res_state, "RELEASED");
    assert_eq!(inventory(&pool, order.variant_id).await, (5, 0, 0));

    // Re-running reconcile MUST NOT double-release stock.
    assert_eq!(
        reconcile_order(
            &pool,
            &provider,
            order.order_id,
            t1420 + Duration::minutes(1)
        )
        .await
        .unwrap(),
        ReconcileOutcome::NoAction
    );
    assert_eq!(inventory(&pool, order.variant_id).await, (5, 0, 0));
    let _ = order.created_at;
}
