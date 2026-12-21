//! T023 — Unified settlement integration tests (FR-010, E12–E15).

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
use sqlx::PgPool;
use tokio::sync::Barrier;
use uuid::Uuid;

struct PendingOrder {
    order_id: Uuid,
    attempt_id: Uuid,
    variant_id: Uuid,
    merchant_ref: String,
    provider_ref: String,
    deadline: DateTime<Utc>,
}

async fn seed(pool: &PgPool) {
    sqlx::raw_sql(include_str!("../../../seeds/mock.sql"))
        .execute(pool)
        .await
        .unwrap();
}

async fn create_pending_order(pool: &PgPool) -> PendingOrder {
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

    let (attempt_id, merchant_ref, deadline): (Uuid, String, DateTime<Utc>) = sqlx::query_as(
        "SELECT p.id, i.merchant_ref, min(r.original_deadline)
         FROM payment_intents i
         JOIN payment_attempts p ON p.intent_id = i.id
         JOIN inventory_reservations r ON r.order_id = i.order_id
         WHERE i.id = $1
         GROUP BY p.id, i.merchant_ref",
    )
    .bind(confirmed.payment_intent_id)
    .fetch_one(pool)
    .await
    .unwrap();

    let provider_ref = Uuid::new_v4().to_string();
    sqlx::query(
        "UPDATE payment_attempts
         SET status = 'PENDING',
             provider_ref = $1,
             expiry = $2,
             verified_at = GREATEST(statement_timestamp(), created_at)
         WHERE id = $3",
    )
    .bind(&provider_ref)
    .bind(deadline)
    .bind(attempt_id)
    .execute(pool)
    .await
    .unwrap();

    PendingOrder {
        order_id: confirmed.order_id,
        attempt_id,
        variant_id,
        merchant_ref,
        provider_ref,
        deadline,
    }
}

fn success_evidence(
    order: &PendingOrder,
    source: EvidenceSource,
    event_key: &str,
) -> PaymentEvidence {
    let paid_at = order.deadline - Duration::minutes(5);
    PaymentEvidence {
        source,
        event_key: event_key.to_owned(),
        provider: MOCK_PROVIDER.to_owned(),
        mode: MOCK_MODE.to_owned(),
        merchant_ref: order.merchant_ref.clone(),
        provider_ref: order.provider_ref.clone(),
        order_id: order.order_id,
        amount_minor: 21_500,
        currency: "THB".to_owned(),
        outcome: ProviderOutcome::Succeeded,
        paid_at: Some(paid_at),
        observed_at: Utc::now(),
    }
}

async fn inventory_state(pool: &PgPool, variant_id: Uuid) -> (i32, i32, i32) {
    sqlx::query_as("SELECT available, reserved, sold FROM inventory WHERE variant_id = $1")
        .bind(variant_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn competing_notification_and_inquiry_settle_once_and_queue_one_paid_outbox(pool: PgPool) {
    seed(&pool).await;
    let order = create_pending_order(&pool).await;
    assert_eq!(inventory_state(&pool, order.variant_id).await, (3, 2, 0));

    let notif = success_evidence(&order, EvidenceSource::Notification, "evt-notif-1");
    let inquiry = success_evidence(&order, EvidenceSource::Inquiry, "evt-inquiry-1");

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

    let settled_count = [&r1, &r2]
        .iter()
        .filter(|r| matches!(r, SettlementOutcome::Settled { .. }))
        .count();
    let already_paid_count = [&r1, &r2]
        .iter()
        .filter(|r| matches!(r, SettlementOutcome::AlreadyPaid))
        .count();
    assert_eq!(settled_count, 1);
    assert_eq!(already_paid_count, 1);

    // Exact same event_key replayed again -> DuplicateEvent.
    assert_eq!(
        apply_payment_evidence(&pool, &notif).await.unwrap(),
        SettlementOutcome::DuplicateEvent
    );

    let order_status: String = sqlx::query_scalar("SELECT status FROM orders WHERE id = $1")
        .bind(order.order_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let attempt_status: String =
        sqlx::query_scalar("SELECT status FROM payment_attempts WHERE id = $1")
            .bind(order.attempt_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let reservation_state: String =
        sqlx::query_scalar("SELECT state FROM inventory_reservations WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let settlements: i64 =
        sqlx::query_scalar("SELECT count(*) FROM settlements WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let paid_jobs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox_jobs WHERE kind = 'paid_notification' AND business_key = $1",
    )
    .bind(order.order_id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();

    assert_eq!(order_status, "PAID");
    assert_eq!(attempt_status, "SUCCEEDED");
    assert_eq!(reservation_state, "CONSUMED");
    assert_eq!(settlements, 1);
    assert_eq!(paid_jobs, 1);
    assert_eq!(inventory_state(&pool, order.variant_id).await, (3, 0, 2));
}

#[sqlx::test(migrations = "../../migrations")]
async fn stale_or_out_of_order_events_never_downgrade_paid_order(pool: PgPool) {
    seed(&pool).await;
    let order = create_pending_order(&pool).await;

    let first = apply_payment_evidence(
        &pool,
        &success_evidence(&order, EvidenceSource::Notification, "evt-paid"),
    )
    .await
    .unwrap();
    assert!(matches!(first, SettlementOutcome::Settled { .. }));

    for (idx, outcome) in [
        ProviderOutcome::Pending,
        ProviderOutcome::Failed,
        ProviderOutcome::Expired,
        ProviderOutcome::Cancelled,
    ]
    .into_iter()
    .enumerate()
    {
        let mut stale = success_evidence(
            &order,
            EvidenceSource::Notification,
            &format!("stale-{idx}"),
        );
        stale.outcome = outcome;
        stale.paid_at = None;
        let res = apply_payment_evidence(&pool, &stale).await.unwrap();
        assert_eq!(
            res,
            SettlementOutcome::IgnoredStale {
                order_id: order.order_id,
                order_status: "PAID".into(),
            }
        );
    }

    let order_status: String = sqlx::query_scalar("SELECT status FROM orders WHERE id = $1")
        .bind(order.order_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let attempt_status: String =
        sqlx::query_scalar("SELECT status FROM payment_attempts WHERE id = $1")
            .bind(order.attempt_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(order_status, "PAID");
    assert_eq!(attempt_status, "SUCCEEDED");
    assert_eq!(inventory_state(&pool, order.variant_id).await, (3, 0, 2));
}

#[sqlx::test(migrations = "../../migrations")]
async fn rejects_unverified_evidence_and_records_terminal_failure_without_releasing_stock(
    pool: PgPool,
) {
    seed(&pool).await;
    let order = create_pending_order(&pool).await;

    let mut wrong_provider = success_evidence(&order, EvidenceSource::Notification, "evt-bad-prov");
    wrong_provider.provider = "untrusted_slip".into();
    assert!(matches!(
        apply_payment_evidence(&pool, &wrong_provider)
            .await
            .unwrap(),
        SettlementOutcome::Rejected { .. }
    ));

    let mut missing_paid_at = success_evidence(&order, EvidenceSource::Inquiry, "evt-no-time");
    missing_paid_at.paid_at = None;
    assert!(matches!(
        apply_payment_evidence(&pool, &missing_paid_at)
            .await
            .unwrap(),
        SettlementOutcome::Rejected { .. }
    ));

    let mut failed = success_evidence(&order, EvidenceSource::Inquiry, "evt-failed");
    failed.outcome = ProviderOutcome::Failed;
    failed.paid_at = None;
    assert_eq!(
        apply_payment_evidence(&pool, &failed).await.unwrap(),
        SettlementOutcome::TerminalRecorded {
            order_id: order.order_id,
            attempt_id: order.attempt_id,
            status: "FAILED".into(),
        }
    );

    let order_status: String = sqlx::query_scalar("SELECT status FROM orders WHERE id = $1")
        .bind(order.order_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let attempt_status: String =
        sqlx::query_scalar("SELECT status FROM payment_attempts WHERE id = $1")
            .bind(order.attempt_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(order_status, "PENDING_PAYMENT");
    assert_eq!(attempt_status, "FAILED");
    assert_eq!(inventory_state(&pool, order.variant_id).await, (3, 2, 0));
}

#[sqlx::test(migrations = "../../migrations")]
async fn anomalies_route_to_review_required_and_preserve_existing_paid_state(pool: PgPool) {
    seed(&pool).await;

    // 1. Amount mismatch -> REVIEW_REQUIRED, stock stays HELD, no settlement.
    let order_amt = create_pending_order(&pool).await;
    let mut wrong_amt = success_evidence(&order_amt, EvidenceSource::Notification, "evt-wrong-amt");
    wrong_amt.amount_minor = 21_499;
    assert_eq!(
        apply_payment_evidence(&pool, &wrong_amt).await.unwrap(),
        SettlementOutcome::ReviewRequired {
            order_id: order_amt.order_id,
            reason: AnomalyReason::AmountMismatch,
        }
    );
    let status: String = sqlx::query_scalar("SELECT status FROM orders WHERE id = $1")
        .bind(order_amt.order_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status, "REVIEW_REQUIRED");
    assert_eq!(
        inventory_state(&pool, order_amt.variant_id).await,
        (3, 2, 0)
    );

    // Reset inventory for next case.
    sqlx::query("UPDATE inventory SET available = 5, reserved = 0, sold = 0")
        .execute(&pool)
        .await
        .unwrap();

    // 2. Paid AFTER expiry -> REVIEW_REQUIRED, stock stays HELD.
    let order_late = create_pending_order(&pool).await;
    let mut paid_after = success_evidence(&order_late, EvidenceSource::Inquiry, "evt-after-exp");
    paid_after.paid_at = Some(order_late.deadline + Duration::seconds(1));
    assert_eq!(
        apply_payment_evidence(&pool, &paid_after).await.unwrap(),
        SettlementOutcome::ReviewRequired {
            order_id: order_late.order_id,
            reason: AnomalyReason::PaidAfterExpiry,
        }
    );
    let status: String = sqlx::query_scalar("SELECT status FROM orders WHERE id = $1")
        .bind(order_late.order_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status, "REVIEW_REQUIRED");
    assert_eq!(
        inventory_state(&pool, order_late.variant_id).await,
        (3, 2, 0)
    );

    // Reset inventory for next case.
    sqlx::query("UPDATE inventory SET available = 5, reserved = 0, sold = 0")
        .execute(&pool)
        .await
        .unwrap();

    // 3. Second different provider_ref succeeds on already-PAID order -> preserves PAID, logs audit.
    let order_dup = create_pending_order(&pool).await;
    assert!(matches!(
        apply_payment_evidence(
            &pool,
            &success_evidence(&order_dup, EvidenceSource::Notification, "evt-first-ok")
        )
        .await
        .unwrap(),
        SettlementOutcome::Settled { .. }
    ));

    let mut second_ref =
        success_evidence(&order_dup, EvidenceSource::Notification, "evt-second-ref");
    second_ref.provider_ref = Uuid::new_v4().to_string();
    assert_eq!(
        apply_payment_evidence(&pool, &second_ref).await.unwrap(),
        SettlementOutcome::ReviewRequired {
            order_id: order_dup.order_id,
            reason: AnomalyReason::DuplicateDifferentProviderRef,
        }
    );
    let status: String = sqlx::query_scalar("SELECT status FROM orders WHERE id = $1")
        .bind(order_dup.order_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let settlements: i64 =
        sqlx::query_scalar("SELECT count(*) FROM settlements WHERE order_id = $1")
            .bind(order_dup.order_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let audit_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE resource_id = $1 AND action = 'PAYMENT_ANOMALY_REVIEW'",
    )
    .bind(order_dup.order_id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(status, "PAID");
    assert_eq!(settlements, 1);
    assert_eq!(audit_rows, 1);
    assert_eq!(
        inventory_state(&pool, order_dup.variant_id).await,
        (3, 0, 2)
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn late_arriving_proof_of_ontime_payment_resolves_review_required_order(pool: PgPool) {
    seed(&pool).await;
    let order = create_pending_order(&pool).await;

    sqlx::query("UPDATE orders SET status = 'REVIEW_REQUIRED' WHERE id = $1")
        .bind(order.order_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE payment_attempts SET status = 'UNKNOWN' WHERE id = $1")
        .bind(order.attempt_id)
        .execute(&pool)
        .await
        .unwrap();

    // Proof arrives late, but paid_at was on time (before deadline).
    let res = apply_payment_evidence(
        &pool,
        &success_evidence(&order, EvidenceSource::Inquiry, "evt-late-proof"),
    )
    .await
    .unwrap();
    assert!(matches!(res, SettlementOutcome::Settled { .. }));

    let status: String = sqlx::query_scalar("SELECT status FROM orders WHERE id = $1")
        .bind(order.order_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status, "PAID");
    assert_eq!(inventory_state(&pool, order.variant_id).await, (3, 0, 2));
}

async fn switch_order_to_gen2_pending(pool: &PgPool, order: &PendingOrder) -> (String, String) {
    sqlx::query("UPDATE payment_attempts SET status = 'CANCELLED', artifact = NULL WHERE id = $1")
        .bind(order.attempt_id)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE orders SET generation = 2 WHERE id = $1")
        .bind(order.order_id)
        .execute(pool)
        .await
        .unwrap();
    let gen2_action_id: Uuid = sqlx::query_scalar(
        "INSERT INTO confirmation_actions
            (action_hash, session_id, owner_id, channel, quote_id, quote_version,
             cart_id, cart_version, method, purpose, generation, order_id, expires_at)
         SELECT sha256(uuid_send(gen_random_uuid())), a.session_id, a.owner_id, a.channel,
                a.quote_id, a.quote_version, a.cart_id, a.cart_version,
                'PROMPTPAY_QR', 'METHOD_CHANGE', 2, $1, CURRENT_TIMESTAMP + interval '10 minutes'
         FROM payment_intents pi
         JOIN consents c ON c.id = pi.consent_id
         JOIN confirmation_actions a ON a.id = c.action_id
         WHERE pi.order_id = $1 AND pi.generation = 1
         RETURNING id",
    )
    .bind(order.order_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let gen2_consent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO consents
            (action_id, order_id, session_id, owner_id, channel, quote_id, quote_version,
             generation, purpose, method, amount_minor, currency, expires_at)
         SELECT a.id, a.order_id, a.session_id, a.owner_id, a.channel, a.quote_id, a.quote_version,
                a.generation, a.purpose, a.method, q.amount_minor, q.currency, a.expires_at
         FROM confirmation_actions a
         JOIN quotes q ON q.id = a.quote_id
         WHERE a.id = $1
         RETURNING id",
    )
    .bind(gen2_action_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let gen2_merchant_ref = format!("{}-g2", order.merchant_ref);
    let gen2_intent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO payment_intents (order_id, generation, consent_id, method, mode, merchant_ref)
         VALUES ($1, 2, $2, 'PROMPTPAY_QR', 'mock', $3) RETURNING id",
    )
    .bind(order.order_id)
    .bind(gen2_consent_id)
    .bind(&gen2_merchant_ref)
    .fetch_one(pool)
    .await
    .unwrap();
    let gen2_provider_ref = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO payment_attempts
            (intent_id, order_id, provider, mode, status, provider_ref, expiry, verified_at)
         VALUES ($1, $2, 'mock_provider', 'mock', 'PENDING', $3, $4, statement_timestamp())",
    )
    .bind(gen2_intent_id)
    .bind(order.order_id)
    .bind(&gen2_provider_ref)
    .bind(order.deadline)
    .execute(pool)
    .await
    .unwrap();
    (gen2_merchant_ref, gen2_provider_ref)
}

#[sqlx::test(migrations = "../../migrations")]
async fn late_success_for_cancelled_attempt_after_method_change_never_double_deducts_or_corrupts_order(
    pool: PgPool,
) {
    seed(&pool).await;

    // Case 1: Method change cancelled generation 1 and opened generation 2 (still PENDING_PAYMENT).
    // A late SUCCEEDED notification for the cancelled generation-1 attempt must route to
    // REVIEW_REQUIRED without consuming stock or creating a settlement.
    let order1 = create_pending_order(&pool).await;
    assert_eq!(inventory_state(&pool, order1.variant_id).await, (3, 2, 0));
    let _ = switch_order_to_gen2_pending(&pool, &order1).await;

    let late_cancelled = success_evidence(
        &order1,
        EvidenceSource::Notification,
        "evt-late-cancelled-pending",
    );
    assert_eq!(
        apply_payment_evidence(&pool, &late_cancelled)
            .await
            .unwrap(),
        SettlementOutcome::ReviewRequired {
            order_id: order1.order_id,
            reason: AnomalyReason::PaidAfterVerifiedCancellation,
        }
    );
    let status1: String = sqlx::query_scalar("SELECT status FROM orders WHERE id = $1")
        .bind(order1.order_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let attempt1_status: String =
        sqlx::query_scalar("SELECT status FROM payment_attempts WHERE id = $1")
            .bind(order1.attempt_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let settlements1: i64 =
        sqlx::query_scalar("SELECT count(*) FROM settlements WHERE order_id = $1")
            .bind(order1.order_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status1, "REVIEW_REQUIRED");
    assert_eq!(attempt1_status, "CANCELLED");
    assert_eq!(settlements1, 0);
    assert_eq!(inventory_state(&pool, order1.variant_id).await, (3, 2, 0));

    // Reset inventory for Case 2.
    sqlx::query("UPDATE inventory SET available = 5, reserved = 0, sold = 0")
        .execute(&pool)
        .await
        .unwrap();

    // Case 2: Method change cancelled generation 1, generation 2 succeeded and settled the order
    // as PAID, then a late SUCCEEDED notification arrives for the cancelled generation-1 attempt.
    // Order must stay PAID, stock must NOT be double-deducted, and only 1 settlement may exist.
    let order2 = create_pending_order(&pool).await;
    let (gen2_merchant_ref, gen2_provider_ref) = switch_order_to_gen2_pending(&pool, &order2).await;

    let mut gen2_success =
        success_evidence(&order2, EvidenceSource::Notification, "evt-gen2-settled");
    gen2_success.merchant_ref = gen2_merchant_ref;
    gen2_success.provider_ref = gen2_provider_ref;
    assert!(matches!(
        apply_payment_evidence(&pool, &gen2_success).await.unwrap(),
        SettlementOutcome::Settled { .. }
    ));
    assert_eq!(inventory_state(&pool, order2.variant_id).await, (3, 0, 2));

    let late_gen1_after_paid = success_evidence(
        &order2,
        EvidenceSource::Notification,
        "evt-late-cancelled-after-paid",
    );
    assert_eq!(
        apply_payment_evidence(&pool, &late_gen1_after_paid)
            .await
            .unwrap(),
        SettlementOutcome::ReviewRequired {
            order_id: order2.order_id,
            reason: AnomalyReason::DuplicateDifferentProviderRef,
        }
    );

    let status2: String = sqlx::query_scalar("SELECT status FROM orders WHERE id = $1")
        .bind(order2.order_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let attempt2_status: String =
        sqlx::query_scalar("SELECT status FROM payment_attempts WHERE id = $1")
            .bind(order2.attempt_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let settlements2: i64 =
        sqlx::query_scalar("SELECT count(*) FROM settlements WHERE order_id = $1")
            .bind(order2.order_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let audit_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE resource_id = $1 AND action = 'PAYMENT_ANOMALY_REVIEW'",
    )
    .bind(order2.order_id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(status2, "PAID");
    assert_eq!(attempt2_status, "CANCELLED");
    assert_eq!(settlements2, 1);
    assert_eq!(audit_rows, 1);
    assert_eq!(inventory_state(&pool, order2.variant_id).await, (3, 0, 2));
}
