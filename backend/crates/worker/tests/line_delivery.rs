//! T040 / T044 / T046 — LINE delivery tests: reply failure, push timeout, stable
//! `X-Line-Retry-Key`, byte-for-byte URL resend, expired link handling (E04, E16, SC-003).

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration as StdDuration, SystemTime},
};

use application::{
    cart::update_cart_item,
    checkout::{ConfirmCheckout, PaymentMethod, confirm_checkout, issue_checkout_action},
    identity::{ChannelBinding, Session, VerifiedIdentity},
    quote::{QuoteRequest, create_quote},
};
use chrono::{DateTime, Duration, Utc};
use infrastructure::line_client::{
    LineClientError, LineMessagingClient, LineOutboundMessage, MockLineClient,
};
use serde_json::json;
use sqlx::{ConnectOptions, PgPool};
use uuid::Uuid;
use worker::{
    create_payment::{
        CreatePaymentConfig, CreatePaymentOutcome, McpPaymentGateway,
        process_next_create_payment_job,
    },
    line_delivery::{
        LineDeliveryConfig, LineDeliveryOutcome, LineDeliveryPayload,
        build_verified_status_message, process_next_line_delivery_job,
    },
};

const ORIGIN: &str = "https://mock-shop.example.invalid";
const LINE_DEST: &str = "U11111111111111111111111111111111";
const LINE_USER: &str = "Uaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

struct LineOrderFixture {
    order_id: Uuid,
    checkout_url: String,
    expires_at: DateTime<Utc>,
}

async fn seed_and_create_line_pending_link(pool: &PgPool) -> LineOrderFixture {
    sqlx::raw_sql(include_str!("../../../seeds/mock.sql"))
        .execute(pool)
        .await
        .unwrap();

    let variant_id: Uuid = sqlx::query_scalar("SELECT id FROM variants WHERE sku = 'tee-black-m'")
        .fetch_one(pool)
        .await
        .unwrap();
    let owner = Uuid::new_v4();
    let session_id: Uuid = sqlx::query_scalar(
        "INSERT INTO sessions (owner_id, channel, line_destination, line_user_id, expires_at)
         VALUES ($1, 'LINE', $2, $3, now() + interval '1 hour') RETURNING id",
    )
    .bind(owner)
    .bind(LINE_DEST)
    .bind(LINE_USER)
    .fetch_one(pool)
    .await
    .unwrap();
    let cart_id: Uuid = sqlx::query_scalar(
        "INSERT INTO carts (session_id, owner_id, channel) VALUES ($1, $2, 'LINE') RETURNING id",
    )
    .bind(session_id)
    .bind(owner)
    .fetch_one(pool)
    .await
    .unwrap();
    let address_id: Uuid = sqlx::query_scalar(
        "INSERT INTO addresses
            (cart_id, owner_id, recipient, phone, address_line, postal_code, service_area)
         VALUES ($1, $2, 'LINE Buyer', '0812345678', '123 Sukhumvit', '10110', 'bangkok')
         RETURNING id",
    )
    .bind(cart_id)
    .bind(owner)
    .fetch_one(pool)
    .await
    .unwrap();

    let s_str = session_id.to_string();
    let o_str = owner.to_string();
    let now = SystemTime::now();
    let binding = ChannelBinding::Line {
        destination: LINE_DEST,
        user_id: LINE_USER,
    };
    let principal = Session {
        id: &s_str,
        owner_id: &o_str,
        binding,
        expires_at: now + StdDuration::from_secs(600),
    }
    .authorize(
        VerifiedIdentity {
            session_id: &s_str,
            binding,
        },
        now,
    )
    .unwrap();

    let v2 = update_cart_item(pool, &principal, cart_id, variant_id, 2, 1)
        .await
        .unwrap();
    let quote = create_quote(
        pool,
        &principal,
        QuoteRequest {
            cart_id,
            cart_version: v2,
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

    let mut mcp_bin = std::env::current_exe().unwrap();
    mcp_bin.pop();
    if mcp_bin.ends_with("deps") {
        mcp_bin.pop();
    }
    mcp_bin.push(format!("mcp-server{}", std::env::consts::EXE_SUFFIX));
    let db_url = pool.connect_options().to_url_lossy().to_string();
    let gateway = McpPaymentGateway::new(pool.clone(), mcp_bin, db_url, ORIGIN).unwrap();
    let created =
        process_next_create_payment_job(pool, &gateway, &CreatePaymentConfig::new(ORIGIN))
            .await
            .unwrap();
    assert!(matches!(created, CreatePaymentOutcome::Recorded { .. }));

    let (artifact, expires_at): (serde_json::Value, DateTime<Utc>) =
        sqlx::query_as("SELECT artifact, expiry FROM payment_attempts WHERE order_id = $1")
            .bind(confirmed.order_id)
            .fetch_one(pool)
            .await
            .unwrap();
    let checkout_url = artifact["checkout_url"].as_str().unwrap().to_owned();

    LineOrderFixture {
        order_id: confirmed.order_id,
        checkout_url,
        expires_at,
    }
}

/// Fault-injecting LINE client: fails reply once, times out push once, then succeeds on retry.
struct FlakyLineClient {
    reply_attempts: AtomicUsize,
    push_attempts: AtomicUsize,
    seen_retry_keys: Arc<Mutex<Vec<Uuid>>>,
    delivered: Arc<Mutex<Vec<LineOutboundMessage>>>,
}

impl FlakyLineClient {
    fn new() -> Self {
        Self {
            reply_attempts: AtomicUsize::new(0),
            push_attempts: AtomicUsize::new(0),
            seen_retry_keys: Arc::new(Mutex::new(Vec::new())),
            delivered: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl LineMessagingClient for FlakyLineClient {
    async fn reply(
        &self,
        _reply_token: &str,
        _message: &LineOutboundMessage,
    ) -> Result<(), LineClientError> {
        self.reply_attempts.fetch_add(1, Ordering::SeqCst);
        Err(LineClientError::ReplyTokenExpired)
    }

    async fn push(
        &self,
        _user_id: &str,
        retry_key: Uuid,
        message: &LineOutboundMessage,
    ) -> Result<(), LineClientError> {
        self.seen_retry_keys.lock().unwrap().push(retry_key);
        let attempt = self.push_attempts.fetch_add(1, Ordering::SeqCst);
        if attempt == 0 {
            return Err(LineClientError::Timeout);
        }
        self.delivered.lock().unwrap().push(message.clone());
        Ok(())
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn reply_failure_and_push_timeout_retry_with_same_key_and_exact_url_without_new_payment(
    pool: PgPool,
) {
    let fixture = seed_and_create_line_pending_link(&pool).await;
    let retry_key = Uuid::new_v4();
    let job_payload = LineDeliveryPayload {
        order_id: fixture.order_id,
        destination: LINE_DEST.into(),
        user_id: LINE_USER.into(),
        reply_token: Some("one-time-reply-token".into()),
        retry_key,
    };

    sqlx::query(
        "INSERT INTO outbox_jobs (kind, business_key, payload)
         VALUES ('delivery_message', $1, $2)",
    )
    .bind(format!("line-link:{}", fixture.order_id))
    .bind(json!(job_payload))
    .execute(&pool)
    .await
    .unwrap();

    let client = FlakyLineClient::new();
    let mut cfg = LineDeliveryConfig::new(ORIGIN);
    cfg.retry_delay = Duration::seconds(0);

    // Attempt 1: reply fails -> immediate push fallback times out -> retry scheduled.
    let first = process_next_line_delivery_job(&pool, &client, &cfg, Utc::now())
        .await
        .unwrap();
    assert!(matches!(first, LineDeliveryOutcome::RetryScheduled { .. }));
    assert_eq!(client.reply_attempts.load(Ordering::SeqCst), 1);
    assert_eq!(client.push_attempts.load(Ordering::SeqCst), 1);

    // Attempt 2: MUST NOT reuse replyToken; retries push with the EXACT SAME X-Line-Retry-Key.
    let second = process_next_line_delivery_job(&pool, &client, &cfg, Utc::now())
        .await
        .unwrap();
    let LineDeliveryOutcome::Delivered {
        via, payment_url, ..
    } = second
    else {
        panic!("expected Delivered on retry, got {second:?}");
    };
    assert_eq!(via, "push");
    assert_eq!(client.reply_attempts.load(Ordering::SeqCst), 1);
    assert_eq!(client.push_attempts.load(Ordering::SeqCst), 2);
    assert_eq!(
        *client.seen_retry_keys.lock().unwrap(),
        vec![retry_key, retry_key]
    );
    // Byte-for-byte identical checkout_url!
    assert_eq!(payment_url.as_deref(), Some(fixture.checkout_url.as_str()));

    // Requesting link again in the same chat while still PENDING returns the exact same URL.
    let resend_client = MockLineClient::new();
    let resend_msg = build_verified_status_message(&pool, &cfg, &job_payload, Utc::now())
        .await
        .unwrap();
    assert_eq!(
        resend_msg.payment_url.as_deref(),
        Some(fixture.checkout_url.as_str())
    );
    let _ = resend_client;

    // Provider create count, intents, and reservations remain strictly 1.
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM mock_provider_payments),
                (SELECT count(*) FROM payment_intents),
                (SELECT count(*) FROM inventory_reservations WHERE state = 'HELD')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counts, (1, 1, 1));

    // After expiry (E16): requesting link returns status + order_id with NO URL and NO new payment.
    let after_expiry = fixture.expires_at + Duration::seconds(1);
    let expired_msg = build_verified_status_message(&pool, &cfg, &job_payload, after_expiry)
        .await
        .unwrap();
    assert!(expired_msg.payment_url.is_none());
    assert!(expired_msg.text.contains(&fixture.order_id.to_string()));
    assert!(expired_msg.text.contains("EXPIRED"));

    let provider_after: i64 = sqlx::query_scalar("SELECT count(*) FROM mock_provider_payments")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(provider_after, 1);

    // UNKNOWN status returns checking message with NO URL and never creates a payment.
    sqlx::query("UPDATE payment_attempts SET status = 'UNKNOWN' WHERE order_id = $1")
        .bind(fixture.order_id)
        .execute(&pool)
        .await
        .unwrap();
    let unknown_msg = build_verified_status_message(&pool, &cfg, &job_payload, Utc::now())
        .await
        .unwrap();
    assert!(unknown_msg.payment_url.is_none());

    // PAID status returns PAID confirmation with NO URL.
    sqlx::query("UPDATE orders SET status = 'PAID' WHERE id = $1")
        .bind(fixture.order_id)
        .execute(&pool)
        .await
        .unwrap();
    let paid_msg = build_verified_status_message(&pool, &cfg, &job_payload, Utc::now())
        .await
        .unwrap();
    assert!(paid_msg.payment_url.is_none());
    assert!(paid_msg.text.contains("PAID"));
}
