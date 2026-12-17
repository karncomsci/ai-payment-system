//! Aggregate operational signals shared by the admin API and worker.

use serde::Serialize;
use sqlx::{FromRow, PgConnection};

#[derive(Debug, FromRow, Serialize)]
pub struct OperationMetrics {
    pub unknown_payments: i64,
    pub orders_in_review: i64,
    pub amount_or_currency_mismatches_last_hour: i64,
    pub payment_jobs_waiting: i64,
    pub oldest_payment_job_seconds: i64,
    pub failed_payment_jobs: i64,
    pub overdue_handoffs: i64,
}

impl OperationMetrics {
    pub fn needs_attention(&self) -> bool {
        self.unknown_payments != 0
            || self.orders_in_review != 0
            || self.amount_or_currency_mismatches_last_hour != 0
            || self.oldest_payment_job_seconds >= 300
            || self.failed_payment_jobs != 0
            || self.overdue_handoffs != 0
    }
}

pub async fn snapshot(connection: &mut PgConnection) -> Result<OperationMetrics, sqlx::Error> {
    sqlx::query_as(
        "WITH payment_jobs AS (
             SELECT state, created_at FROM outbox_jobs
             WHERE kind IN ('create_payment', 'create_stripe_checkout',
                            'reconcile_stripe_checkout', 'admin_reconcile_payment')
               AND state <> 'COMPLETED'
         )
         SELECT
             (SELECT count(*) FROM payment_attempts WHERE status = 'UNKNOWN') AS unknown_payments,
             (SELECT count(*) FROM orders WHERE status = 'REVIEW_REQUIRED') AS orders_in_review,
             (SELECT count(*) FROM audit_logs WHERE action = 'PAYMENT_ANOMALY_REVIEW'
                 AND details->>'reason' IN ('AMOUNT_MISMATCH', 'CURRENCY_MISMATCH')
                 AND created_at >= statement_timestamp() - interval '1 hour')
                 AS amount_or_currency_mismatches_last_hour,
             count(*) FILTER (WHERE state IN ('PENDING', 'PROCESSING')) AS payment_jobs_waiting,
             coalesce(extract(epoch FROM (statement_timestamp() - min(created_at)
                 FILTER (WHERE state IN ('PENDING', 'PROCESSING'))))::bigint, 0) AS oldest_payment_job_seconds,
             count(*) FILTER (WHERE state = 'FAILED') AS failed_payment_jobs,
             (SELECT count(*) FROM handoff_tickets WHERE state <> 'CLOSED'
                 AND updated_at < statement_timestamp() - interval '15 minutes') AS overdue_handoffs
         FROM payment_jobs",
    )
    .fetch_one(connection)
    .await
}
