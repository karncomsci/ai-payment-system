//! LINE inbox worker consumer using lease + `FOR UPDATE SKIP LOCKED` (T041).
//!
//! Claims committed `line_inbox` rows, resolves or creates the verified LINE `sessions`
//! and `carts` binding for `(destination, user_id)`, authorizes an `application::identity::Principal`,
//! and dispatches to the event processor (T043 `line_chat`).

use std::{
    future::Future,
    time::{Duration as StdDuration, SystemTime, UNIX_EPOCH},
};

use application::identity::{ChannelBinding, Principal, Session, VerifiedIdentity};
use chrono::{DateTime, Duration, Utc};
use infrastructure::jobs::{Job, JobError, claim_job, complete_job, fail_job};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

const LINE_SESSION_TTL_HOURS: i32 = 24;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct LineInboxPayload {
    pub event_type: String,
    pub user_id: String,
    pub timestamp: Option<i64>,
    pub reply_token: Option<String>,
    pub message_text: Option<String>,
    pub postback_data: Option<String>,
}

#[derive(Clone, Debug)]
pub struct LineInboxContext {
    pub job_id: Uuid,
    pub destination: String,
    pub webhook_event_id: String,
    pub session_id: Uuid,
    pub owner_id: Uuid,
    pub cart_id: Uuid,
    pub payload: LineInboxPayload,
    pub session_expires_at: SystemTime,
    session_id_str: String,
    owner_id_str: String,
}

impl LineInboxContext {
    pub fn principal(&self) -> Option<Principal<'_>> {
        let binding = ChannelBinding::Line {
            destination: &self.destination,
            user_id: &self.payload.user_id,
        };
        Session {
            id: &self.session_id_str,
            owner_id: &self.owner_id_str,
            binding,
            expires_at: self.session_expires_at,
        }
        .authorize(
            VerifiedIdentity {
                session_id: &self.session_id_str,
                binding,
            },
            SystemTime::now(),
        )
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LineInboxError {
    #[error(transparent)]
    Job(#[from] JobError),
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("handler error: {0}")]
    Handler(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LineInboxOutcome {
    NoJob,
    Processed {
        job_id: Uuid,
        webhook_event_id: String,
    },
    Failed {
        job_id: Uuid,
        retry_scheduled: bool,
    },
}

#[derive(FromRow)]
struct InboxMeta {
    destination: String,
    webhook_event_id: String,
}

#[derive(FromRow)]
struct LineSessionRow {
    id: Uuid,
    owner_id: Uuid,
    expires_at: DateTime<Utc>,
}

/// Claim and process the next `PENDING` `line_inbox` job.
pub async fn process_next_line_inbox_job<F, Fut>(
    pool: &PgPool,
    lease_duration: Duration,
    retry_delay: Duration,
    max_attempts: i32,
    handler: F,
) -> Result<LineInboxOutcome, LineInboxError>
where
    F: FnOnce(LineInboxContext) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    let Some(job): Option<Job<LineInboxPayload>> =
        claim_job(pool, "line_inbox", lease_duration, max_attempts).await?
    else {
        return Ok(LineInboxOutcome::NoJob);
    };

    let meta: InboxMeta =
        sqlx::query_as("SELECT destination, webhook_event_id FROM line_inbox WHERE id = $1")
            .bind(job.id)
            .fetch_one(pool)
            .await?;

    let (session, cart_id) =
        resolve_or_create_line_session(pool, &meta.destination, &job.payload.user_id).await?;

    let ctx = LineInboxContext {
        job_id: job.id,
        destination: meta.destination,
        webhook_event_id: meta.webhook_event_id.clone(),
        session_id: session.id,
        owner_id: session.owner_id,
        cart_id,
        payload: job.payload,
        session_expires_at: datetime_to_system_time(session.expires_at),
        session_id_str: session.id.to_string(),
        owner_id_str: session.owner_id.to_string(),
    };

    match handler(ctx).await {
        Ok(()) => {
            complete_job(pool, "line_inbox", job.id).await?;
            Ok(LineInboxOutcome::Processed {
                job_id: job.id,
                webhook_event_id: meta.webhook_event_id,
            })
        }
        Err(_) => {
            let retry_scheduled = job.attempts < max_attempts;
            let next_retry = if retry_scheduled {
                Some(Utc::now() + retry_delay)
            } else {
                None
            };
            fail_job(pool, "line_inbox", job.id, next_retry).await?;
            Ok(LineInboxOutcome::Failed {
                job_id: job.id,
                retry_scheduled,
            })
        }
    }
}

async fn resolve_or_create_line_session(
    pool: &PgPool,
    destination: &str,
    user_id: &str,
) -> Result<(LineSessionRow, Uuid), sqlx::Error> {
    let mut tx = pool.begin().await?;

    let existing: Option<LineSessionRow> = sqlx::query_as(
        "SELECT id, owner_id, expires_at
         FROM sessions
         WHERE channel = 'LINE'
           AND line_destination = $1
           AND line_user_id = $2
           AND expires_at > statement_timestamp()
         ORDER BY expires_at DESC
         LIMIT 1",
    )
    .bind(destination)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;

    let session = if let Some(row) = existing {
        row
    } else {
        let owner_id = Uuid::new_v4();
        sqlx::query_as(
            "INSERT INTO sessions (owner_id, channel, line_destination, line_user_id, expires_at)
             VALUES ($1, 'LINE', $2, $3, statement_timestamp() + make_interval(hours => $4))
             RETURNING id, owner_id, expires_at",
        )
        .bind(owner_id)
        .bind(destination)
        .bind(user_id)
        .bind(LINE_SESSION_TTL_HOURS)
        .fetch_one(&mut *tx)
        .await?
    };

    let existing_cart: Option<Uuid> = sqlx::query_scalar(
        "SELECT c.id
         FROM carts c
         WHERE c.session_id = $1
           AND c.owner_id = $2
           AND c.channel = 'LINE'
           AND NOT EXISTS (
               SELECT 1 FROM orders o WHERE o.cart_id = c.id AND o.cart_version = c.version
           )
         ORDER BY c.created_at DESC
         LIMIT 1",
    )
    .bind(session.id)
    .bind(session.owner_id)
    .fetch_optional(&mut *tx)
    .await?;

    let cart_id = if let Some(id) = existing_cart {
        id
    } else {
        sqlx::query_scalar(
            "INSERT INTO carts (session_id, owner_id, channel)
             VALUES ($1, $2, 'LINE')
             RETURNING id",
        )
        .bind(session.id)
        .bind(session.owner_id)
        .fetch_one(&mut *tx)
        .await?
    };

    tx.commit().await?;
    Ok((session, cart_id))
}

fn datetime_to_system_time(dt: DateTime<Utc>) -> SystemTime {
    let secs = dt.timestamp();
    let nanos = dt.timestamp_subsec_nanos();
    if secs >= 0 {
        UNIX_EPOCH + StdDuration::new(secs as u64, nanos)
    } else {
        UNIX_EPOCH
    }
}
