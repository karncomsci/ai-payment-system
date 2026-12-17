//! Integration tests for job lease mechanism.
//!
//! These tests verify the inbox/outbox pattern with PostgreSQL.
//! Run with: cargo test --test jobs_integration -- --test-threads=1
//!
//! Prerequisites:
//! - PostgreSQL test database
//! - Migrations applied up to 0005_events.sql

use chrono::{DateTime, Duration, Utc};
use infrastructure::jobs::{Job, claim_job, complete_job, fail_job, recover_expired_leases};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct TestPayload {
    intent_id: String,
    amount: i64,
}

/// Test: Two workers claim different jobs using SKIP LOCKED
#[sqlx::test(migrations = "../../migrations")]
async fn test_concurrent_claim(pool: PgPool) -> Result<(), Box<dyn std::error::Error>> {
    // Insert two pending jobs
    let payload1 = TestPayload {
        intent_id: "intent-1".to_string(),
        amount: 21500,
    };
    let payload2 = TestPayload {
        intent_id: "intent-2".to_string(),
        amount: 13500,
    };

    sqlx::query(
        r#"
        INSERT INTO outbox_jobs (kind, business_key, payload)
        VALUES ($1, $2, $3)
        "#,
    )
    .bind("create_payment")
    .bind(&payload1.intent_id)
    .bind(serde_json::to_value(&payload1)?)
    .execute(&pool)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO outbox_jobs (kind, business_key, payload)
        VALUES ($1, $2, $3)
        "#,
    )
    .bind("create_payment")
    .bind(&payload2.intent_id)
    .bind(serde_json::to_value(&payload2)?)
    .execute(&pool)
    .await?;

    // Worker 1 claims a job
    let job1: Option<Job<TestPayload>> =
        claim_job(&pool, "outbox_jobs", Duration::minutes(5), 3).await?;

    assert!(job1.is_some(), "Worker 1 should claim a job");
    let job1 = job1.unwrap();

    // Worker 2 claims another job
    let job2: Option<Job<TestPayload>> =
        claim_job(&pool, "outbox_jobs", Duration::minutes(5), 3).await?;

    assert!(job2.is_some(), "Worker 2 should claim a job");
    let job2 = job2.unwrap();

    // Verify different jobs were claimed
    assert_ne!(job1.id, job2.id, "Workers must claim different jobs");

    // Verify payloads are different
    assert_ne!(
        job1.payload.intent_id, job2.payload.intent_id,
        "Claimed jobs should have different payloads"
    );

    // Worker 3 tries to claim - no jobs left
    let job3: Option<Job<TestPayload>> =
        claim_job(&pool, "outbox_jobs", Duration::minutes(5), 3).await?;

    assert!(job3.is_none(), "No jobs should be available for Worker 3");

    // Cleanup
    complete_job(&pool, "outbox_jobs", job1.id).await?;
    complete_job(&pool, "outbox_jobs", job2.id).await?;

    Ok(())
}

/// Test: Recover expired leases
#[sqlx::test(migrations = "../../migrations")]
async fn test_lease_recovery(pool: PgPool) -> Result<(), Box<dyn std::error::Error>> {
    // Insert a job with expired lease
    let payload = TestPayload {
        intent_id: "expired-intent".to_string(),
        amount: 10000,
    };

    let expired_lease = Utc::now() - Duration::minutes(10);

    let job_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO outbox_jobs (kind, business_key, payload, state, lease_until, attempts)
        VALUES ($1, $2, $3, 'PROCESSING', $4, 1)
        RETURNING id
        "#,
    )
    .bind("delivery_message")
    .bind(&payload.intent_id)
    .bind(serde_json::to_value(&payload)?)
    .bind(expired_lease)
    .fetch_one(&pool)
    .await?;

    // Recover expired leases
    let recovered = recover_expired_leases(&pool, "outbox_jobs").await?;

    assert_eq!(recovered, 1, "Should recover 1 expired lease");

    // Verify job is back to PENDING
    let (state, lease): (String, Option<DateTime<Utc>>) = sqlx::query_as(
        r#"
        SELECT state, lease_until
        FROM outbox_jobs
        WHERE id = $1
        "#,
    )
    .bind(job_id)
    .fetch_one(&pool)
    .await?;

    assert_eq!(state, "PENDING", "Job should be PENDING after recovery");
    assert!(lease.is_none(), "Lease should be cleared");

    // Cleanup
    sqlx::query("DELETE FROM outbox_jobs WHERE id = $1")
        .bind(job_id)
        .execute(&pool)
        .await?;

    Ok(())
}

/// Test: Complete job workflow
#[sqlx::test(migrations = "../../migrations")]
async fn test_complete_job_workflow(pool: PgPool) -> Result<(), Box<dyn std::error::Error>> {
    // Insert a job
    let payload = TestPayload {
        intent_id: "complete-intent".to_string(),
        amount: 50000,
    };

    sqlx::query(
        r#"
        INSERT INTO outbox_jobs (kind, business_key, payload)
        VALUES ($1, $2, $3)
        "#,
    )
    .bind("paid_notification")
    .bind(&payload.intent_id)
    .bind(serde_json::to_value(&payload)?)
    .execute(&pool)
    .await?;

    // Claim the job
    let job: Job<TestPayload> = claim_job(&pool, "outbox_jobs", Duration::minutes(5), 3)
        .await?
        .expect("Should claim the job");

    // Complete the job
    complete_job(&pool, "outbox_jobs", job.id).await?;

    // Verify state is COMPLETED
    let state: String = sqlx::query_scalar(
        r#"
        SELECT state
        FROM outbox_jobs
        WHERE id = $1
        "#,
    )
    .bind(job.id)
    .fetch_one(&pool)
    .await?;

    assert_eq!(state, "COMPLETED", "Job should be COMPLETED");

    // Cleanup
    sqlx::query("DELETE FROM outbox_jobs WHERE id = $1")
        .bind(job.id)
        .execute(&pool)
        .await?;

    Ok(())
}

/// Test: Fail job with retry
#[sqlx::test(migrations = "../../migrations")]
async fn test_fail_job_with_retry(pool: PgPool) -> Result<(), Box<dyn std::error::Error>> {
    // Insert a job
    let payload = TestPayload {
        intent_id: "retry-intent".to_string(),
        amount: 30000,
    };

    sqlx::query(
        r#"
        INSERT INTO outbox_jobs (kind, business_key, payload)
        VALUES ($1, $2, $3)
        "#,
    )
    .bind("create_payment")
    .bind(&payload.intent_id)
    .bind(serde_json::to_value(&payload)?)
    .execute(&pool)
    .await?;

    // Claim the job
    let job: Job<TestPayload> = claim_job(&pool, "outbox_jobs", Duration::minutes(5), 3)
        .await?
        .expect("Should claim the job");

    // Fail with retry
    let next_retry = Utc::now() + Duration::minutes(10);
    fail_job(&pool, "outbox_jobs", job.id, Some(next_retry)).await?;

    // Verify state is PENDING with next_run_at set
    let (state, next_run): (String, Option<chrono::DateTime<Utc>>) = sqlx::query_as(
        r#"
        SELECT state, next_run_at
        FROM outbox_jobs
        WHERE id = $1
        "#,
    )
    .bind(job.id)
    .fetch_one(&pool)
    .await?;

    assert_eq!(state, "PENDING", "Job should be PENDING for retry");
    assert!(next_run.is_some(), "next_run_at should be set");

    // Cleanup
    sqlx::query("DELETE FROM outbox_jobs WHERE id = $1")
        .bind(job.id)
        .execute(&pool)
        .await?;

    Ok(())
}

/// Test: Fail job without retry (exhausted)
#[sqlx::test(migrations = "../../migrations")]
async fn test_fail_job_exhausted(pool: PgPool) -> Result<(), Box<dyn std::error::Error>> {
    // Insert a job
    let payload = TestPayload {
        intent_id: "exhausted-intent".to_string(),
        amount: 15000,
    };

    sqlx::query(
        r#"
        INSERT INTO outbox_jobs (kind, business_key, payload, attempts)
        VALUES ($1, $2, $3, 2)
        "#,
    )
    .bind("delivery_message")
    .bind(&payload.intent_id)
    .bind(serde_json::to_value(&payload)?)
    .execute(&pool)
    .await?;

    // Claim the job (will be attempt 3)
    let job: Job<TestPayload> = claim_job(&pool, "outbox_jobs", Duration::minutes(5), 3)
        .await?
        .expect("Should claim the job");

    assert_eq!(job.attempts, 3, "Should be on attempt 3");

    // Fail without retry (exhausted)
    fail_job(&pool, "outbox_jobs", job.id, None).await?;

    // Verify state is FAILED
    let state: String = sqlx::query_scalar(
        r#"
        SELECT state
        FROM outbox_jobs
        WHERE id = $1
        "#,
    )
    .bind(job.id)
    .fetch_one(&pool)
    .await?;

    assert_eq!(state, "FAILED", "Job should be FAILED");

    // Cleanup
    sqlx::query("DELETE FROM outbox_jobs WHERE id = $1")
        .bind(job.id)
        .execute(&pool)
        .await?;

    Ok(())
}

/// Test: LINE inbox deduplication
#[sqlx::test(migrations = "../../migrations")]
async fn test_line_inbox_deduplication(pool: PgPool) -> Result<(), Box<dyn std::error::Error>> {
    let destination = "U1234567890abcdef1234567890abcdef";
    let event_id = "event-12345";
    let payload = serde_json::json!({
        "type": "message",
        "text": "hello"
    });

    // Insert first event
    sqlx::query(
        r#"
        INSERT INTO line_inbox (destination, webhook_event_id, payload)
        VALUES ($1, $2, $3)
        "#,
    )
    .bind(destination)
    .bind(event_id)
    .bind(&payload)
    .execute(&pool)
    .await?;

    // Try to insert duplicate - should fail
    let result = sqlx::query(
        r#"
        INSERT INTO line_inbox (destination, webhook_event_id, payload)
        VALUES ($1, $2, $3)
        "#,
    )
    .bind(destination)
    .bind(event_id)
    .bind(&payload)
    .execute(&pool)
    .await;

    assert!(
        result.is_err(),
        "Duplicate webhook event should be rejected"
    );

    // Cleanup
    sqlx::query("DELETE FROM line_inbox WHERE destination = $1 AND webhook_event_id = $2")
        .bind(destination)
        .bind(event_id)
        .execute(&pool)
        .await?;

    Ok(())
}

/// Test: Max attempts limit
#[sqlx::test(migrations = "../../migrations")]
async fn test_max_attempts_limit(pool: PgPool) -> Result<(), Box<dyn std::error::Error>> {
    // Insert a job with high attempts
    let payload = TestPayload {
        intent_id: "max-attempts".to_string(),
        amount: 20000,
    };

    sqlx::query(
        r#"
        INSERT INTO outbox_jobs (kind, business_key, payload, attempts)
        VALUES ($1, $2, $3, 3)
        "#,
    )
    .bind("create_payment")
    .bind(&payload.intent_id)
    .bind(serde_json::to_value(&payload)?)
    .execute(&pool)
    .await?;

    // Try to claim with max_attempts = 3 (should not claim)
    let job: Option<Job<TestPayload>> =
        claim_job(&pool, "outbox_jobs", Duration::minutes(5), 3).await?;

    assert!(
        job.is_none(),
        "Job with attempts >= max_attempts should not be claimed"
    );

    // Cleanup
    sqlx::query("DELETE FROM outbox_jobs WHERE business_key = $1")
        .bind(&payload.intent_id)
        .execute(&pool)
        .await?;

    Ok(())
}
