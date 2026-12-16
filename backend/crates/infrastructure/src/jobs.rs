//! Job lease mechanism for inbox/outbox pattern.
//!
//! This module provides functions to claim, complete, fail, and recover jobs
//! using PostgreSQL's FOR UPDATE SKIP LOCKED for distributed processing.
//!
//! # Key Guarantees
//!
//! - Only one worker claims a job at a time (via SKIP LOCKED)
//! - Commit happens BEFORE network operations (create payment, send message)
//! - Expired leases are recoverable without duplicate processing
//! - Idempotency is enforced at the business key level

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

/// Job state in the inbox/outbox tables
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "text")]
pub enum JobState {
    #[sqlx(rename = "PENDING")]
    Pending,
    #[sqlx(rename = "PROCESSING")]
    Processing,
    #[sqlx(rename = "COMPLETED")]
    Completed,
    #[sqlx(rename = "FAILED")]
    Failed,
}

/// Job kind for outbox_jobs table
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "text")]
pub enum JobKind {
    #[sqlx(rename = "create_payment")]
    CreatePayment,
    #[sqlx(rename = "create_stripe_checkout")]
    CreateStripeCheckout,
    #[sqlx(rename = "reconcile_stripe_checkout")]
    ReconcileStripeCheckout,
    #[sqlx(rename = "admin_reconcile_payment")]
    AdminReconcilePayment,
    #[sqlx(rename = "delivery_message")]
    DeliveryMessage,
    #[sqlx(rename = "paid_notification")]
    PaidNotification,
}

impl JobKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CreatePayment => "create_payment",
            Self::CreateStripeCheckout => "create_stripe_checkout",
            Self::ReconcileStripeCheckout => "reconcile_stripe_checkout",
            Self::AdminReconcilePayment => "admin_reconcile_payment",
            Self::DeliveryMessage => "delivery_message",
            Self::PaidNotification => "paid_notification",
        }
    }
}

/// A claimed job with its payload
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job<T> {
    pub id: Uuid,
    pub payload: T,
    pub attempts: i32,
    pub created_at: DateTime<Utc>,
}

/// Error types for job operations
#[derive(Debug, thiserror::Error)]
pub enum JobError {
    #[error("Database error: {0}")]
    Database(#[from] sqlx::Error),

    #[error("Job not found: {0}")]
    NotFound(Uuid),

    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
}

/// Claim a job from the specified table using lease mechanism.
///
/// This function:
/// 1. Finds a PENDING job that is ready to run (next_run_at <= now or NULL)
/// 2. Uses FOR UPDATE SKIP LOCKED to avoid contention
/// 3. Updates state to PROCESSING, sets lease_until, increments attempts
/// 4. Commits the transaction BEFORE returning
///
/// The caller MUST NOT perform network operations while holding the transaction.
///
/// # Arguments
///
/// * `pool` - Database connection pool
/// * `table` - Either "line_inbox" or "outbox_jobs"
/// * `lease_duration` - How long to hold the lease (e.g., 5 minutes)
/// * `max_attempts` - Maximum retry attempts (jobs exceeding this are skipped)
///
/// # Returns
///
/// - `Ok(Some(job))` if a job was claimed
/// - `Ok(None)` if no jobs are available
/// - `Err(...)` on database errors
///
/// # Example
///
/// ```rust,no_run
/// # use chrono::Duration;
/// # use sqlx::PgPool;
/// # use infrastructure::jobs::claim_job;
/// # async fn example(pool: PgPool) -> Result<(), Box<dyn std::error::Error>> {
/// let job = claim_job::<serde_json::Value>(
///     &pool,
///     "outbox_jobs",
///     Duration::minutes(5),
///     3
/// ).await?;
///
/// if let Some(job) = job {
///     // Job is claimed, transaction is committed
///     // Now safe to perform network operations
///     println!("Processing job: {:?}", job.id);
/// }
/// # Ok(())
/// # }
/// ```
pub async fn claim_job<T>(
    pool: &PgPool,
    table: &str,
    lease_duration: Duration,
    max_attempts: i32,
) -> Result<Option<Job<T>>, JobError>
where
    T: for<'de> Deserialize<'de> + Send + Unpin,
{
    // Validate table name to prevent SQL injection
    if table != "line_inbox" && table != "outbox_jobs" {
        return Err(JobError::Database(sqlx::Error::Protocol(format!(
            "Invalid table name: {table}"
        ))));
    }

    // Start a transaction to ensure atomicity
    let mut tx = pool.begin().await?;

    // Claim a job using SKIP LOCKED
    let query = format!(
        r#"
        SELECT id, payload, attempts, created_at
        FROM {}
        WHERE state = 'PENDING'
          AND (next_run_at IS NULL OR next_run_at <= $1)
          AND attempts < $2
        ORDER BY created_at
        LIMIT 1
        FOR UPDATE SKIP LOCKED
        "#,
        table
    );

    let now = Utc::now();
    let row: Option<(Uuid, sqlx::types::JsonValue, i32, DateTime<Utc>)> = sqlx::query_as(&query)
        .bind(now)
        .bind(max_attempts)
        .fetch_optional(&mut *tx)
        .await?;

    let Some((id, payload_json, attempts, created_at)) = row else {
        // No jobs available
        tx.commit().await?;
        return Ok(None);
    };

    // Update the job to PROCESSING with lease
    let lease_until = now + lease_duration;
    let update_query = format!(
        r#"
        UPDATE {}
        SET state = 'PROCESSING',
            lease_until = $1,
            attempts = attempts + 1,
            updated_at = $2
        WHERE id = $3
        "#,
        table
    );

    sqlx::query(&update_query)
        .bind(lease_until)
        .bind(now)
        .bind(id)
        .execute(&mut *tx)
        .await?;

    // Commit BEFORE returning (crucial for safety)
    tx.commit().await?;

    // Deserialize payload after commit
    let payload: T = serde_json::from_value(payload_json)?;

    Ok(Some(Job {
        id,
        payload,
        attempts: attempts + 1, // Reflect the incremented value
        created_at,
    }))
}

/// Claim a pending outbox job of a specific kind using `FOR UPDATE SKIP LOCKED`.
///
/// Commits the lease transaction before returning so no database locks are held
/// during subsequent network or MCP calls.
pub async fn claim_outbox_job_of_kind<T>(
    pool: &PgPool,
    kind: JobKind,
    lease_duration: Duration,
    max_attempts: i32,
) -> Result<Option<Job<T>>, JobError>
where
    T: for<'de> Deserialize<'de> + Send + Unpin,
{
    let lease_secs = lease_duration.num_seconds().max(1);
    let mut tx = pool.begin().await?;

    let row: Option<(Uuid, sqlx::types::JsonValue, i32, DateTime<Utc>)> = sqlx::query_as(
        r#"
        SELECT id, payload, attempts, created_at
        FROM outbox_jobs
        WHERE kind = $1
          AND state = 'PENDING'
          AND (next_run_at IS NULL OR next_run_at <= statement_timestamp())
          AND attempts < $2
        ORDER BY created_at
        LIMIT 1
        FOR UPDATE SKIP LOCKED
        "#,
    )
    .bind(kind.as_str())
    .bind(max_attempts)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((id, payload_json, attempts, created_at)) = row else {
        tx.commit().await?;
        return Ok(None);
    };

    sqlx::query(
        r#"
        UPDATE outbox_jobs
        SET state = 'PROCESSING',
            lease_until = statement_timestamp() + ($1 * interval '1 second'),
            attempts = attempts + 1,
            updated_at = statement_timestamp()
        WHERE id = $2
        "#,
    )
    .bind(lease_secs)
    .bind(id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    let payload: T = serde_json::from_value(payload_json)?;
    Ok(Some(Job {
        id,
        payload,
        attempts: attempts + 1,
        created_at,
    }))
}

/// Mark a job as completed.
///
/// This function:
/// 1. Updates state to COMPLETED
/// 2. Clears lease_until and next_run_at
///
/// # Arguments
///
/// * `pool` - Database connection pool
/// * `table` - Either "line_inbox" or "outbox_jobs"
/// * `job_id` - ID of the job to complete
///
/// # Returns
///
/// - `Ok(())` on success
/// - `Err(JobError::NotFound)` if job doesn't exist
/// - `Err(...)` on database errors
pub async fn complete_job(pool: &PgPool, table: &str, job_id: Uuid) -> Result<(), JobError> {
    // Validate table name
    if table != "line_inbox" && table != "outbox_jobs" {
        return Err(JobError::Database(sqlx::Error::Protocol(format!(
            "Invalid table name: {table}"
        ))));
    }

    let query = format!(
        r#"
        UPDATE {}
        SET state = 'COMPLETED',
            lease_until = NULL,
            next_run_at = NULL,
            updated_at = $1
        WHERE id = $2
        "#,
        table
    );

    let result = sqlx::query(&query)
        .bind(Utc::now())
        .bind(job_id)
        .execute(pool)
        .await?;

    if result.rows_affected() == 0 {
        return Err(JobError::NotFound(job_id));
    }

    Ok(())
}

/// Mark a job as failed with optional retry scheduling.
///
/// This function:
/// 1. If `next_retry` is Some: sets state to PENDING, next_run_at to the specified time
/// 2. If `next_retry` is None: sets state to FAILED (exhausted retries)
/// 3. Clears lease_until in both cases
///
/// # Arguments
///
/// * `pool` - Database connection pool
/// * `table` - Either "line_inbox" or "outbox_jobs"
/// * `job_id` - ID of the job that failed
/// * `next_retry` - When to retry (None = no more retries)
///
/// # Returns
///
/// - `Ok(())` on success
/// - `Err(JobError::NotFound)` if job doesn't exist
/// - `Err(...)` on database errors
///
/// # Example
///
/// ```rust,no_run
/// # use chrono::{Duration, Utc};
/// # use sqlx::PgPool;
/// # use uuid::Uuid;
/// # use infrastructure::jobs::fail_job;
/// # async fn example(pool: PgPool, job_id: Uuid) -> Result<(), Box<dyn std::error::Error>> {
/// // Retry after exponential backoff
/// let next_retry = Utc::now() + Duration::minutes(5);
/// fail_job(&pool, "outbox_jobs", job_id, Some(next_retry)).await?;
///
/// // Or mark as permanently failed
/// fail_job(&pool, "outbox_jobs", job_id, None).await?;
/// # Ok(())
/// # }
/// ```
pub async fn fail_job(
    pool: &PgPool,
    table: &str,
    job_id: Uuid,
    next_retry: Option<DateTime<Utc>>,
) -> Result<(), JobError> {
    // Validate table name
    if table != "line_inbox" && table != "outbox_jobs" {
        return Err(JobError::Database(sqlx::Error::Protocol(format!(
            "Invalid table name: {table}"
        ))));
    }

    let (new_state, next_run_at) = if next_retry.is_some() {
        ("PENDING", next_retry)
    } else {
        ("FAILED", None)
    };

    let query = format!(
        r#"
        UPDATE {}
        SET state = $1,
            lease_until = NULL,
            next_run_at = $2,
            updated_at = $3
        WHERE id = $4
        "#,
        table
    );

    let result = sqlx::query(&query)
        .bind(new_state)
        .bind(next_run_at)
        .bind(Utc::now())
        .bind(job_id)
        .execute(pool)
        .await?;

    if result.rows_affected() == 0 {
        return Err(JobError::NotFound(job_id));
    }

    Ok(())
}

/// Recover jobs with expired leases.
///
/// This function:
/// 1. Finds all jobs in PROCESSING state with lease_until < now
/// 2. Resets them to PENDING state
/// 3. Clears lease_until (keeps attempts count and next_run_at)
///
/// Should be called periodically by a maintenance worker or scheduler.
///
/// # Arguments
///
/// * `pool` - Database connection pool
/// * `table` - Either "line_inbox" or "outbox_jobs"
///
/// # Returns
///
/// - `Ok(count)` - Number of jobs recovered
/// - `Err(...)` on database errors
///
/// # Example
///
/// ```rust,no_run
/// # use sqlx::PgPool;
/// # use infrastructure::jobs::recover_expired_leases;
/// # async fn example(pool: PgPool) -> Result<(), Box<dyn std::error::Error>> {
/// let recovered = recover_expired_leases(&pool, "outbox_jobs").await?;
/// println!("Recovered {} expired leases", recovered);
/// # Ok(())
/// # }
/// ```
pub async fn recover_expired_leases(pool: &PgPool, table: &str) -> Result<u64, JobError> {
    // Validate table name
    if table != "line_inbox" && table != "outbox_jobs" {
        return Err(JobError::Database(sqlx::Error::Protocol(format!(
            "Invalid table name: {table}"
        ))));
    }

    let query = format!(
        r#"
        UPDATE {}
        SET state = 'PENDING',
            lease_until = NULL,
            updated_at = $1
        WHERE state = 'PROCESSING'
          AND lease_until < $2
        "#,
        table
    );

    let now = Utc::now();
    let result = sqlx::query(&query)
        .bind(now)
        .bind(now)
        .execute(pool)
        .await?;

    Ok(result.rows_affected())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Note: These are unit tests for the types and serialization.
    // Integration tests with a real database should be in tests/ directory.

    #[test]
    fn test_job_state_serialization() {
        let pending = JobState::Pending;
        let json = serde_json::to_string(&pending).unwrap();
        assert_eq!(json, r#""Pending""#);

        let deserialized: JobState = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized, JobState::Pending);
    }

    #[test]
    fn test_job_kind_serialization() {
        let kind = JobKind::CreatePayment;
        let json = serde_json::to_string(&kind).unwrap();
        assert_eq!(json, r#""CreatePayment""#);

        let deserialized: JobKind = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized, JobKind::CreatePayment);
    }

    #[test]
    fn test_job_serialization() {
        #[derive(Debug, Serialize, Deserialize, PartialEq)]
        struct TestPayload {
            intent_id: String,
            amount: i64,
        }

        let job = Job {
            id: Uuid::new_v4(),
            payload: TestPayload {
                intent_id: "test-intent".to_string(),
                amount: 21500,
            },
            attempts: 1,
            created_at: Utc::now(),
        };

        let json = serde_json::to_string(&job).unwrap();
        let deserialized: Job<TestPayload> = serde_json::from_str(&json).unwrap();

        assert_eq!(deserialized.id, job.id);
        assert_eq!(deserialized.payload, job.payload);
        assert_eq!(deserialized.attempts, job.attempts);
    }
}
