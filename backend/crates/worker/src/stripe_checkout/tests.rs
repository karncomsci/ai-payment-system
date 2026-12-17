use std::time::{Duration as StdDuration, SystemTime};

use application::{
    cart::update_cart_item,
    checkout::{ConfirmCheckout, PaymentMethod, confirm_checkout, issue_checkout_action},
    identity::{ChannelBinding, Session as ShopperSession, VerifiedIdentity},
    method_change::{
        CancellationError, CancellationGateway, ChangeError, ChangeView, ProviderPayment,
        ProviderPaymentStatus, confirm_change, request_change,
    },
    quote::{QuoteRequest, create_checkout_quote},
};
use infrastructure::stripe::{Charge, PaymentIntent, PaymentIntentRef};

use super::*;

struct MockCancellationMustNotRun;

impl CancellationGateway for MockCancellationMustNotRun {
    async fn cancel_pending(
        &self,
        _: &str,
        _: DateTime<Utc>,
    ) -> Result<Option<ProviderPayment>, CancellationError> {
        panic!("a Stripe attempt cannot enter the mock method-change gateway")
    }
}

async fn order(pool: &PgPool) -> Attempt {
    order_with_hold(pool, domain::payment::STRIPE_HOLD_MINUTES).await
}

async fn order_with_hold(pool: &PgPool, hold_minutes: i32) -> Attempt {
    sqlx::raw_sql(include_str!("../../../../seeds/mock.sql"))
        .execute(pool)
        .await
        .unwrap();
    let (session_id, owner_id): (Uuid, Uuid) = sqlx::query_as(
        "INSERT INTO sessions (owner_id, channel, cookie_hash, expires_at)
         VALUES (gen_random_uuid(), 'WEB', sha256(uuid_send(gen_random_uuid())), now() + interval '1 hour')
         RETURNING id, owner_id",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let cart_id: Uuid = sqlx::query_scalar(
        "INSERT INTO carts (session_id, owner_id, channel) VALUES ($1, $2, 'WEB') RETURNING id",
    )
    .bind(session_id)
    .bind(owner_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let address_id: Uuid = sqlx::query_scalar(
        "INSERT INTO addresses (cart_id, owner_id, recipient, phone, address_line, postal_code, service_area)
         VALUES ($1, $2, 'Test Buyer', '0800000000', '1 Test Rd', '10110', 'bangkok') RETURNING id",
    )
    .bind(cart_id)
    .bind(owner_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let variant_id: Uuid = sqlx::query_scalar("SELECT id FROM variants WHERE sku = 'tee-black-m'")
        .fetch_one(pool)
        .await
        .unwrap();

    let session_id = session_id.to_string();
    let owner_id = owner_id.to_string();
    let now = SystemTime::now();
    let principal = ShopperSession {
        id: &session_id,
        owner_id: &owner_id,
        binding: ChannelBinding::Web,
        expires_at: now + StdDuration::from_secs(600),
    }
    .authorize(
        VerifiedIdentity {
            session_id: &session_id,
            binding: ChannelBinding::Web,
        },
        now,
    )
    .unwrap();
    let cart_version = update_cart_item(pool, &principal, cart_id, variant_id, 1, 1)
        .await
        .unwrap();
    let quote = create_checkout_quote(
        pool,
        &principal,
        QuoteRequest {
            cart_id,
            cart_version,
            address_id,
            shipping_option: "STANDARD",
            coupon: None,
        },
        10,
        true,
    )
    .await
    .unwrap();
    let method = PaymentMethod::Stripe;
    let action_ref = issue_checkout_action(pool, &principal, quote.quote_id, quote.version, method)
        .await
        .unwrap();
    let confirmed = confirm_checkout(
        pool,
        &principal,
        ConfirmCheckout {
            quote_id: quote.quote_id,
            quote_version: quote.version,
            action_ref,
            method,
        },
        hold_minutes,
    )
    .await
    .unwrap();
    sqlx::query(
        "UPDATE payment_attempts SET status='PENDING', provider_ref='cs_test_fixture',
             expiry=(SELECT date_trunc('second', min(original_deadline))
                     FROM inventory_reservations WHERE order_id=$2)
         WHERE intent_id=$1",
    )
    .bind(confirmed.payment_intent_id)
    .bind(confirmed.order_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query_as(&format!("{ATTEMPT_FIELDS} AND i.id=$1"))
        .bind(confirmed.payment_intent_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

struct ExpiredSession<'a> {
    pool: &'a PgPool,
    attempt: &'a Attempt,
}

impl CancellationGateway for ExpiredSession<'_> {
    async fn cancel_pending(
        &self,
        merchant_ref: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<ProviderPayment>, CancellationError> {
        let attempt = self.attempt;
        assert_eq!(merchant_ref, attempt.merchant_ref);
        // The expire webhook can arrive while the cancellation call is in flight.
        apply_inquiry(
            self.pool,
            attempt,
            Some("evt_expire_while_switching"),
            now,
            Ok(session(attempt, "expired", "unpaid", attempt.amount_minor)),
        )
        .await
        .unwrap();
        assert_state(self.pool, attempt, ("PENDING_PAYMENT", "HELD", 1, 0)).await;
        Ok(Some(ProviderPayment {
            provider_ref: attempt.provider_ref.clone().unwrap(),
            merchant_ref: merchant_ref.into(),
            order_id: attempt.order_id,
            amount_minor: attempt.amount_minor,
            currency: "THB".into(),
            status: ProviderPaymentStatus::Cancelled,
            paid_at: None,
        }))
    }
}

async fn shopper_for_order(pool: &PgPool, order_id: Uuid) -> (String, String) {
    sqlx::query_as(
        "SELECT c.session_id::text, o.owner_id::text
         FROM orders o JOIN carts c ON c.id=o.cart_id WHERE o.id=$1",
    )
    .bind(order_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn stripe_switch_reuses_order_after_verified_expiry_and_creates_one_replacement(
    pool: PgPool,
) {
    let attempt = order(&pool).await;
    let (session_id, owner_id) = shopper_for_order(&pool, attempt.order_id).await;
    let now = SystemTime::now();
    let principal = ShopperSession {
        id: &session_id,
        owner_id: &owner_id,
        binding: ChannelBinding::Web,
        expires_at: now + StdDuration::from_secs(600),
    }
    .authorize(
        VerifiedIdentity {
            session_id: &session_id,
            binding: ChannelBinding::Web,
        },
        now,
    )
    .unwrap();
    let method = PaymentMethod::StripePromptpay;
    let result = request_change(
        &pool,
        &principal,
        attempt.order_id,
        attempt.attempt_id,
        method,
        &ExpiredSession {
            pool: &pool,
            attempt: &attempt,
        },
    )
    .await
    .unwrap();
    let ChangeView::AwaitingConfirmation {
        action_ref,
        expires_at,
        ..
    } = result
    else {
        panic!("expected a replacement action, received {result:?}");
    };
    assert_eq!(expires_at, attempt.deadline - Duration::minutes(31));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM payment_intents WHERE order_id=$1")
        .bind(attempt.order_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
    let (first, second) = tokio::join!(
        confirm_change(&pool, &principal, attempt.order_id, action_ref, method),
        confirm_change(&pool, &principal, attempt.order_id, action_ref, method),
    );
    first.unwrap();
    second.unwrap();
    let attempts: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT i.generation, i.method, p.status FROM payment_intents i
         JOIN payment_attempts p ON p.intent_id=i.id WHERE i.order_id=$1 ORDER BY i.generation",
    )
    .bind(attempt.order_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        attempts,
        [
            (1, "STRIPE".to_owned(), "CANCELLED".to_owned()),
            (2, "STRIPE_PROMPTPAY".to_owned(), "CREATED".to_owned()),
        ]
    );
    assert_state(&pool, &attempt, ("PENDING_PAYMENT", "HELD", 1, 0)).await;
    let jobs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM outbox_jobs WHERE kind='create_stripe_checkout'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(jobs, 2);
    apply_inquiry(
        &pool,
        &attempt,
        Some("evt_paid_after_verified_cancellation"),
        Utc::now(),
        Ok(paid_session(&attempt, attempt.amount_minor)),
    )
    .await
    .unwrap();
    assert_state(&pool, &attempt, ("REVIEW_REQUIRED", "HELD", 1, 0)).await;
    let settlements: i64 = sqlx::query_scalar("SELECT count(*) FROM settlements")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(settlements, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn stripe_switch_window_closes_before_the_original_session_is_cancelled(pool: PgPool) {
    let attempt = order_with_hold(&pool, 30).await;
    let (session_id, owner_id) = shopper_for_order(&pool, attempt.order_id).await;
    let now = SystemTime::now();
    let principal = ShopperSession {
        id: &session_id,
        owner_id: &owner_id,
        binding: ChannelBinding::Web,
        expires_at: now + StdDuration::from_secs(600),
    }
    .authorize(
        VerifiedIdentity {
            session_id: &session_id,
            binding: ChannelBinding::Web,
        },
        now,
    )
    .unwrap();
    let change = request_change(
        &pool,
        &principal,
        attempt.order_id,
        attempt.attempt_id,
        PaymentMethod::StripePromptpay,
        &MockCancellationMustNotRun,
    )
    .await;
    assert!(matches!(change, Err(ChangeError::Expired)));
    let requests: i64 = sqlx::query_scalar("SELECT count(*) FROM method_change_requests")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(requests, 0);
    assert_state(&pool, &attempt, ("PENDING_PAYMENT", "HELD", 1, 0)).await;
}

fn session(attempt: &Attempt, status: &str, payment_status: &str, amount: i64) -> Session {
    Session {
        id: attempt.provider_ref.clone().unwrap(),
        client_secret: None,
        client_reference_id: Some(attempt.merchant_ref.clone()),
        livemode: false,
        status: status.into(),
        payment_status: payment_status.into(),
        amount_total: Some(amount),
        currency: Some("thb".into()),
        expires_at: attempt.deadline.timestamp(),
        payment_intent: None,
    }
}

fn paid_session(attempt: &Attempt, amount: i64) -> Session {
    let mut session = session(attempt, "complete", "paid", amount);
    session.payment_intent = Some(PaymentIntentRef::Expanded(PaymentIntent {
        id: "pi_fixture".into(),
        status: "succeeded".into(),
        amount_received: amount,
        currency: "thb".into(),
        livemode: false,
        latest_charge: Some(Charge {
            paid: true,
            status: "succeeded".into(),
        }),
    }));
    session
}

async fn assert_state(pool: &PgPool, attempt: &Attempt, expected: (&str, &str, i32, i32)) {
    let (order, reservation, reserved, sold): (String, String, i32, i32) = sqlx::query_as(
        "SELECT o.status, r.state, i.reserved, i.sold FROM orders o
         JOIN inventory_reservations r ON r.order_id=o.id
         JOIN inventory i ON i.variant_id=r.variant_id WHERE o.id=$1",
    )
    .bind(attempt.order_id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(
        (order.as_str(), reservation.as_str(), reserved, sold),
        expected
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn stripe_rejects_a_paid_session_with_an_amount_different_from_the_order(pool: PgPool) {
    let attempt = order(&pool).await;
    apply_inquiry(
        &pool,
        &attempt,
        Some("evt_wrong_amount"),
        attempt.deadline - Duration::minutes(1),
        Ok(paid_session(&attempt, attempt.amount_minor + 1)),
    )
    .await
    .unwrap();
    assert_state(&pool, &attempt, ("REVIEW_REQUIRED", "HELD", 1, 0)).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn stripe_timeout_and_unverified_expiry_hold_stock_until_the_intent_is_canceled(
    pool: PgPool,
) {
    let attempt = order(&pool).await;
    let result = apply_inquiry(&pool, &attempt, None, attempt.deadline, Err(StripeError)).await;
    assert!(matches!(result, Err(StripeWorkError::Stripe(_))));
    let (state, hold_until): (String, DateTime<Utc>) = sqlx::query_as(
        "SELECT p.status, r.hold_until FROM payment_attempts p
         JOIN inventory_reservations r ON r.order_id=p.order_id WHERE p.id=$1",
    )
    .bind(attempt.attempt_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, "UNKNOWN");
    assert_eq!(hold_until, attempt.deadline + Duration::minutes(15));
    let metrics = application::operations::snapshot(&mut pool.acquire().await.unwrap())
        .await
        .unwrap();
    assert_eq!(metrics.unknown_payments, 1);
    assert!(metrics.needs_attention());

    let (session_id, owner_id): (String, String) = sqlx::query_as(
        "SELECT c.session_id::text, o.owner_id::text
         FROM orders o JOIN carts c ON c.id=o.cart_id WHERE o.id=$1",
    )
    .bind(attempt.order_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let now = SystemTime::now();
    let principal = ShopperSession {
        id: &session_id,
        owner_id: &owner_id,
        binding: ChannelBinding::Web,
        expires_at: now + StdDuration::from_secs(600),
    }
    .authorize(
        VerifiedIdentity {
            session_id: &session_id,
            binding: ChannelBinding::Web,
        },
        now,
    )
    .unwrap();
    let change = request_change(
        &pool,
        &principal,
        attempt.order_id,
        attempt.attempt_id,
        PaymentMethod::PromptpayQr,
        &MockCancellationMustNotRun,
    )
    .await;
    assert!(matches!(change, Err(ChangeError::NotFound)));

    let mut expired = session(&attempt, "expired", "unpaid", attempt.amount_minor);
    expired.payment_intent = Some(PaymentIntentRef::Id("pi_unexpanded".into()));
    let after_hold = hold_until + Duration::seconds(1);
    apply_inquiry(&pool, &attempt, None, after_hold, Ok(expired))
        .await
        .unwrap();
    assert_state(&pool, &attempt, ("REVIEW_REQUIRED", "HELD", 1, 0)).await;
    let result = apply_inquiry(&pool, &attempt, None, after_hold, Err(StripeError)).await;
    assert!(matches!(result, Err(StripeWorkError::Stripe(_))));
    let review_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE resource_id=$1 AND action='PAYMENT_UNKNOWN_REVIEW_REQUIRED'",
    )
    .bind(attempt.order_id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(review_count, 1);

    let mut expired = session(&attempt, "expired", "unpaid", attempt.amount_minor);
    expired.payment_intent = Some(PaymentIntentRef::Expanded(PaymentIntent {
        id: "pi_unexpanded".into(),
        status: "canceled".into(),
        amount_received: 0,
        currency: "thb".into(),
        livemode: false,
        latest_charge: None,
    }));
    apply_inquiry(&pool, &attempt, None, after_hold, Ok(expired))
        .await
        .unwrap();
    assert_state(&pool, &attempt, ("CANCELLED", "RELEASED", 0, 0)).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn stripe_payment_first_verified_after_expiry_does_not_consume_stock(pool: PgPool) {
    let attempt = order(&pool).await;
    apply_inquiry(
        &pool,
        &attempt,
        Some("evt_late"),
        attempt.deadline + Duration::seconds(1),
        Ok(paid_session(&attempt, attempt.amount_minor)),
    )
    .await
    .unwrap();
    assert_state(&pool, &attempt, ("REVIEW_REQUIRED", "HELD", 1, 0)).await;
}
