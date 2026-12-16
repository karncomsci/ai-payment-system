//! Decoupled LINE message delivery worker (`outbox_jobs.kind = 'delivery_message'`, T044).
//!
//! Safety invariants (`contracts/channels.md`, FR-006, FR-008, E04, E11, E16):
//! - Has NO authority to create payments, mutate payment state, or reserve stock.
//! - Re-reads the latest committed order & payment attempt before sending every message.
//! - Sends the exact byte-for-byte existing `checkout_url` ONLY when `status == PENDING` and
//!   unexpired (`expiry > now`) and verified against the configured HTTPS checkout origin.
//! - When expired/failed/cancelled: sends order number + status with NO URL and creates nothing new.
//! - When PAID/SUCCEEDED: sends PAID confirmation with NO URL.
//! - When UNKNOWN/REVIEW_REQUIRED: notifies checking status with NO URL and never invites re-payment.
//! - Uses `replyToken` at most ONCE (attempt 1); on reply failure or retry, falls back to `push`
//!   with the same stable `X-Line-Retry-Key` for the same logical delivery job.

use chrono::{DateTime, Duration, Utc};
use infrastructure::{
    jobs::{Job, JobError, JobKind, claim_outbox_job_of_kind, complete_job, fail_job},
    line_client::{LineClientError, LineMessagingClient, LineOutboundMessage},
    mock_payment::MockPaymentProvider,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct LineDeliveryPayload {
    pub order_id: Uuid,
    pub destination: String,
    pub user_id: String,
    pub reply_token: Option<String>,
    pub retry_key: Uuid,
}

#[derive(Clone, Debug)]
pub struct LineDeliveryConfig {
    pub checkout_origin: String,
    pub lease_duration: Duration,
    pub retry_delay: Duration,
    pub max_attempts: i32,
}

impl LineDeliveryConfig {
    pub fn new(checkout_origin: impl Into<String>) -> Self {
        Self {
            checkout_origin: checkout_origin.into(),
            lease_duration: Duration::minutes(2),
            retry_delay: Duration::seconds(10),
            max_attempts: 5,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LineDeliveryOutcome {
    NoJob,
    Delivered {
        job_id: Uuid,
        order_id: Uuid,
        via: &'static str,
        payment_url: Option<String>,
    },
    RetryScheduled {
        job_id: Uuid,
        order_id: Uuid,
    },
    FailedExhausted {
        job_id: Uuid,
        order_id: Uuid,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum LineDeliveryError {
    #[error(transparent)]
    Job(#[from] JobError),
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
}

#[derive(FromRow)]
struct LineOrderPaymentState {
    order_status: String,
    amount_minor: i64,
    attempt_status: String,
    provider_ref: Option<String>,
    artifact: Option<Value>,
    expiry: Option<DateTime<Utc>>,
}

/// Claim and process the next `delivery_message` outbox job using controlled clock `now`.
pub async fn process_next_line_delivery_job<C: LineMessagingClient>(
    pool: &PgPool,
    client: &C,
    config: &LineDeliveryConfig,
    now: DateTime<Utc>,
) -> Result<LineDeliveryOutcome, LineDeliveryError> {
    let Some(job): Option<Job<LineDeliveryPayload>> = claim_outbox_job_of_kind(
        pool,
        JobKind::DeliveryMessage,
        config.lease_duration,
        config.max_attempts,
    )
    .await?
    else {
        return Ok(LineDeliveryOutcome::NoJob);
    };

    process_claimed_line_delivery_job(pool, client, config, job, now).await
}

pub async fn process_claimed_line_delivery_job<C: LineMessagingClient>(
    pool: &PgPool,
    client: &C,
    config: &LineDeliveryConfig,
    job: Job<LineDeliveryPayload>,
    now: DateTime<Utc>,
) -> Result<LineDeliveryOutcome, LineDeliveryError> {
    let message = build_verified_status_message(pool, config, &job.payload, now).await?;

    // Attempt 1 may try one-time replyToken first; if reply fails (or on retry attempts > 1),
    // NEVER reuse replyToken — fall back to push with the stable retry_key.
    let delivery_result: Result<&'static str, LineClientError> = if job.attempts == 1
        && let Some(ref reply_token) = job.payload.reply_token
        && !reply_token.trim().is_empty()
    {
        match client.reply(reply_token, &message).await {
            Ok(()) => Ok("reply"),
            Err(_) => {
                // Fall back immediately to push with stable retry_key (never reuse reply_token).
                client
                    .push(&job.payload.user_id, job.payload.retry_key, &message)
                    .await
                    .map(|()| "push")
            }
        }
    } else {
        client
            .push(&job.payload.user_id, job.payload.retry_key, &message)
            .await
            .map(|()| "push")
    };

    match delivery_result {
        Ok(via) => {
            complete_job(pool, "outbox_jobs", job.id).await?;
            Ok(LineDeliveryOutcome::Delivered {
                job_id: job.id,
                order_id: job.payload.order_id,
                via,
                payment_url: message.payment_url,
            })
        }
        Err(LineClientError::PushNotAllowed) => {
            fail_job(pool, "outbox_jobs", job.id, None).await?;
            Ok(LineDeliveryOutcome::FailedExhausted {
                job_id: job.id,
                order_id: job.payload.order_id,
            })
        }
        Err(_) => {
            if job.attempts < config.max_attempts {
                fail_job(
                    pool,
                    "outbox_jobs",
                    job.id,
                    Some(Utc::now() + config.retry_delay),
                )
                .await?;
                Ok(LineDeliveryOutcome::RetryScheduled {
                    job_id: job.id,
                    order_id: job.payload.order_id,
                })
            } else {
                fail_job(pool, "outbox_jobs", job.id, None).await?;
                Ok(LineDeliveryOutcome::FailedExhausted {
                    job_id: job.id,
                    order_id: job.payload.order_id,
                })
            }
        }
    }
}

/// Build an outbound LINE status/link message strictly from committed DB state.
/// Read-only: never creates a payment or extends an expiry.
pub async fn build_verified_status_message(
    pool: &PgPool,
    config: &LineDeliveryConfig,
    payload: &LineDeliveryPayload,
    now: DateTime<Utc>,
) -> Result<LineOutboundMessage, sqlx::Error> {
    let row: Option<LineOrderPaymentState> = sqlx::query_as(
        "SELECT o.status AS order_status,
                o.amount_minor,
                p.status AS attempt_status,
                p.provider_ref,
                p.artifact,
                p.expiry
         FROM orders o
         JOIN carts c ON c.id = o.cart_id
         JOIN sessions s ON s.id = c.session_id
         JOIN payment_intents i ON i.order_id = o.id AND i.generation = o.generation
         JOIN payment_attempts p ON p.intent_id = i.id AND p.order_id = o.id
         WHERE o.id = $1
           AND o.channel = 'LINE'
           AND s.channel = 'LINE'
           AND s.line_destination = $2
           AND s.line_user_id = $3
         ORDER BY p.created_at DESC
         LIMIT 1",
    )
    .bind(payload.order_id)
    .bind(&payload.destination)
    .bind(&payload.user_id)
    .fetch_optional(pool)
    .await?;

    let Some(row) = row else {
        return Ok(LineOutboundMessage {
            text: format!("ไม่พบคำสั่งซื้อ {} ในบัญชี LINE นี้ครับ", payload.order_id),
            payment_url: None,
            postback_action_ref: None,
        });
    };

    let baht = row.amount_minor / 100;
    if row.order_status == "PAID" || row.attempt_status == "SUCCEEDED" {
        let receipt_origin = config.checkout_origin.trim_end_matches('/');
        return Ok(LineOutboundMessage {
            text: format!(
                "[TEST] คำสั่งซื้อ {} ชำระเงินสำเร็จแล้ว ยอด ฿{} (PAID) ดูและพิมพ์ใบเสร็จได้ที่ {}/order/{}",
                payload.order_id, baht, receipt_origin, payload.order_id
            ),
            payment_url: None,
            postback_action_ref: None,
        });
    }

    if row.attempt_status == "UNKNOWN"
        || row.attempt_status == "REVIEW_REQUIRED"
        || row.order_status == "REVIEW_REQUIRED"
    {
        return Ok(LineOutboundMessage {
            text: format!(
                "[TEST] คำสั่งซื้อ {} กำลังตรวจสอบสถานะการชำระเงิน กรุณารอสักครู่โดยไม่ต้องชำระซ้ำ",
                payload.order_id
            ),
            payment_url: None,
            postback_action_ref: None,
        });
    }

    if row.attempt_status == "PENDING"
        && let Some(expiry) = row.expiry
        && expiry > now
        && let Some(ref artifact) = row.artifact
        && let Some(url_str) = artifact.get("checkout_url").and_then(Value::as_str)
        && let Some(ref pref) = row.provider_ref
        && let Ok(pref_uuid) = Uuid::parse_str(pref)
        && let Ok(checker) = MockPaymentProvider::new(pool.clone(), &config.checkout_origin)
        && checker.owns_checkout_url(url_str, payload.order_id, pref_uuid)
    {
        return Ok(LineOutboundMessage {
            text: format!(
                "[TEST] ลิงก์ชำระเงินสำหรับคำสั่งซื้อ {} ยอด ฿{} (สถานะ PENDING)",
                payload.order_id, baht
            ),
            payment_url: Some(url_str.to_owned()),
            postback_action_ref: None,
        });
    }

    // Expired, failed, cancelled, or still CREATED without a live URL -> NEVER send a URL.
    let status_label = if row.attempt_status == "PENDING" {
        "EXPIRED"
    } else {
        row.attempt_status.as_str()
    };
    Ok(LineOutboundMessage {
        text: format!(
            "[TEST] คำสั่งซื้อ {} สถานะ {} ไม่สามารถใช้ลิงก์เดิมได้แล้วครับ",
            payload.order_id, status_label
        ),
        payment_url: None,
        postback_action_ref: None,
    })
}
