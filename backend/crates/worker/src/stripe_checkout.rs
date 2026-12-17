//! Order-bound Stripe test sessions. All provider calls happen after the outbox lease commits.

#[cfg(test)]
mod tests;

use application::settlement::{
    EvidenceSource, PaymentEvidence, ProviderOutcome, STRIPE_MODE, STRIPE_PROVIDER,
    apply_payment_evidence,
};
use chrono::{DateTime, Duration, Utc};
use infrastructure::{
    jobs::{Job, JobError, JobKind, claim_outbox_job_of_kind},
    stripe::{Session, Stripe, StripeError},
};
use serde::Deserialize;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::reconcile::{ReconcileError, handle_unknown_at_clock, release_if_non_payable};

#[derive(Debug, thiserror::Error)]
pub enum StripeWorkError {
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Job(#[from] JobError),
    #[error(transparent)]
    Stripe(#[from] StripeError),
    #[error(transparent)]
    Settlement(#[from] application::settlement::SettlementError),
    #[error(transparent)]
    Reconcile(#[from] ReconcileError),
}

#[derive(Deserialize)]
struct Create {
    intent_id: Uuid,
}

#[derive(Deserialize)]
struct Notify {
    session_id: String,
    event_id: String,
}

#[derive(FromRow)]
struct Attempt {
    order_id: Uuid,
    attempt_id: Uuid,
    idempotency_key: Uuid,
    merchant_ref: String,
    amount_minor: i64,
    provider_ref: Option<String>,
    status: String,
    method: String,
    deadline: DateTime<Utc>,
}

const ATTEMPT_FIELDS: &str = "SELECT o.id AS order_id, p.id AS attempt_id, i.idempotency_key,
    i.merchant_ref, o.amount_minor, p.provider_ref, p.status, i.method,
    (SELECT min(r.original_deadline) FROM inventory_reservations r WHERE r.order_id=o.id) AS deadline
    FROM payment_attempts p JOIN payment_intents i ON p.intent_id=i.id
    JOIN orders o ON p.order_id=o.id AND i.order_id=o.id
    WHERE p.mode='stripe_test' AND p.provider='stripe' AND i.mode=p.mode";

async fn finish_job<T>(pool: &PgPool, job: &Job<T>, retry: bool) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE outbox_jobs SET state=CASE WHEN $3 AND attempts < 5 THEN 'PENDING'
            WHEN $3 THEN 'FAILED' ELSE 'COMPLETED' END,
            next_run_at=CASE WHEN $3 AND attempts < 5 THEN statement_timestamp() + interval '15 seconds' END,
            lease_until=NULL, updated_at=statement_timestamp()
        WHERE id=$1 AND attempts=$2 AND state='PROCESSING'")
        .bind(job.id).bind(job.attempts).bind(retry).execute(pool).await?;
    Ok(())
}

pub async fn process_stripe_jobs(pool: &PgPool, stripe: &Stripe) -> Result<(), StripeWorkError> {
    if let Some(job) = claim_outbox_job_of_kind::<Create>(
        pool,
        JobKind::CreateStripeCheckout,
        Duration::minutes(2),
        5,
    )
    .await?
    {
        let result = create_order_session(pool, stripe, job.payload.intent_id).await;
        finish_job(pool, &job, result.is_err()).await?;
        result?;
    }
    if let Some(job) = claim_outbox_job_of_kind::<Notify>(
        pool,
        JobKind::ReconcileStripeCheckout,
        Duration::minutes(2),
        5,
    )
    .await?
    {
        let result = async {
            if let Some(attempt) =
                sqlx::query_as::<_, Attempt>(&format!("{ATTEMPT_FIELDS} AND p.provider_ref=$1"))
                    .bind(&job.payload.session_id)
                    .fetch_optional(pool)
                    .await?
            {
                reconcile(pool, stripe, attempt, Some(&job.payload.event_id)).await?;
            }
            Ok::<_, StripeWorkError>(())
        }
        .await;
        finish_job(pool, &job, result.is_err()).await?;
        result?;
    }
    Ok(())
}

async fn create_order_session(
    pool: &PgPool,
    stripe: &Stripe,
    intent_id: Uuid,
) -> Result<(), StripeWorkError> {
    let Some(attempt) = sqlx::query_as::<_, Attempt>(&format!(
        "{ATTEMPT_FIELDS}
        AND i.id=$1 AND i.generation=o.generation AND o.status='PENDING_PAYMENT'
        AND p.status IN ('CREATED','UNKNOWN') AND p.provider_ref IS NULL"
    ))
    .bind(intent_id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(());
    };
    // The API closes the change window a minute before Stripe's minimum so
    // the queued worker still has time to send the provider request.
    if attempt.deadline <= Utc::now() + Duration::minutes(30) + Duration::seconds(15) {
        return Err(StripeError.into());
    }

    let provider_method = match attempt.method.as_str() {
        "STRIPE" => "card",
        "STRIPE_PROMPTPAY" => "promptpay",
        _ => return Err(StripeError.into()),
    };
    let form = stripe
        .form(&attempt.merchant_ref)
        .extend_pairs([
            ("payment_method_types[0]", provider_method),
            ("line_items[0][quantity]", "1"),
            ("line_items[0][price_data][currency]", "thb"),
            (
                "line_items[0][price_data][product_data][name]",
                "Saidee Store order",
            ),
            (
                "line_items[0][price_data][unit_amount]",
                &attempt.amount_minor.to_string(),
            ),
            ("expires_at", &attempt.deadline.timestamp().to_string()),
        ])
        .finish();
    let session = stripe
        .create(form, attempt.idempotency_key.to_string())
        .await?;
    if !session.owned_by(&attempt.merchant_ref)
        || session.amount_total != Some(attempt.amount_minor)
        || session.currency.as_deref() != Some("thb")
        || session.expires_at != attempt.deadline.timestamp()
        || session.status != "open"
        || session.payment_status != "unpaid"
    {
        return Err(StripeError.into());
    }

    sqlx::query(
        "UPDATE payment_attempts SET provider_ref=$1, status='PENDING', expiry=to_timestamp($2),
             verified_at=statement_timestamp(), updated_at=statement_timestamp()
         WHERE id=$3 AND provider_ref IS NULL AND status IN ('CREATED','UNKNOWN')",
    )
    .bind(session.id)
    .bind(session.expires_at as f64)
    .bind(attempt.attempt_id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn reconcile_stripe_orders(
    pool: &PgPool,
    stripe: &Stripe,
) -> Result<(), StripeWorkError> {
    let attempts = sqlx::query_as::<_, Attempt>(&format!("{ATTEMPT_FIELDS}
        AND i.generation=o.generation AND o.status IN ('PENDING_PAYMENT','REVIEW_REQUIRED')
        AND (p.status='EXPIRED'
            OR (p.status='CANCELLED' AND EXISTS (SELECT 1 FROM inventory_reservations r
                WHERE r.order_id=o.id AND r.state='HELD' AND r.hold_until <= statement_timestamp()))
            OR (p.status IN ('CREATED','PENDING','UNKNOWN','REVIEW_REQUIRED')
            AND ((p.provider_ref IS NOT NULL AND (p.verified_at IS NULL OR p.verified_at < statement_timestamp() - interval '10 seconds'))
                 OR (p.provider_ref IS NULL AND p.status <> 'REVIEW_REQUIRED' AND EXISTS (SELECT 1 FROM inventory_reservations r
                     WHERE r.order_id=o.id AND r.state='HELD' AND r.hold_until <= statement_timestamp())))))
        ORDER BY p.verified_at NULLS FIRST LIMIT 8" )).fetch_all(pool).await?;
    for attempt in attempts {
        if matches!(attempt.status.as_str(), "EXPIRED" | "CANCELLED") {
            release_if_non_payable(pool, attempt.order_id, Utc::now()).await?;
            continue;
        }
        match reconcile(pool, stripe, attempt, None).await {
            Ok(()) | Err(StripeWorkError::Stripe(_)) => (),
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

async fn reconcile(
    pool: &PgPool,
    stripe: &Stripe,
    attempt: Attempt,
    event_id: Option<&str>,
) -> Result<(), StripeWorkError> {
    let response = match attempt.provider_ref.as_deref() {
        Some(id) => stripe.get(id).await,
        None => Err(StripeError),
    };
    apply_inquiry(pool, &attempt, event_id, Utc::now(), response).await
}

async fn apply_inquiry(
    pool: &PgPool,
    attempt: &Attempt,
    event_id: Option<&str>,
    observed_at: DateTime<Utc>,
    response: Result<Session, StripeError>,
) -> Result<(), StripeWorkError> {
    let result = match response {
        Ok(session) => apply_session(pool, attempt, event_id, observed_at, session).await,
        Err(error) => Err(error.into()),
    };
    if matches!(result, Err(StripeWorkError::Stripe(_))) {
        record_unresolved_inquiry(pool, attempt, observed_at).await?;
    }
    result
}

async fn record_unresolved_inquiry(
    pool: &PgPool,
    attempt: &Attempt,
    observed_at: DateTime<Utc>,
) -> Result<(), StripeWorkError> {
    sqlx::query(
        "UPDATE payment_attempts SET verified_at=GREATEST(verified_at, $2, created_at) WHERE id=$1",
    )
    .bind(attempt.attempt_id)
    .bind(observed_at)
    .execute(pool)
    .await?;
    if observed_at >= attempt.deadline {
        handle_unknown_at_clock(pool, attempt.order_id, attempt.attempt_id, observed_at).await?;
    }
    Ok(())
}

async fn apply_session(
    pool: &PgPool,
    attempt: &Attempt,
    event_id: Option<&str>,
    observed_at: DateTime<Utc>,
    session: Session,
) -> Result<(), StripeWorkError> {
    let id = attempt.provider_ref.as_deref().ok_or(StripeError)?;
    if session.id != id || !session.owned_by(&attempt.merchant_ref) {
        return Err(StripeError.into());
    }
    let amount = session.amount_total.ok_or(StripeError)?;
    let currency = session
        .currency
        .as_deref()
        .ok_or(StripeError)?
        .to_ascii_uppercase();
    let (outcome, paid_at) = match (session.status.as_str(), session.payment_status.as_str()) {
        ("complete", "paid") => {
            let intent = session
                .verified_paid_intent(amount, &currency)
                .ok_or(StripeError)?;
            let recorded = sqlx::query(
                "UPDATE payment_attempts SET provider_payment_intent=$1 WHERE id=$2
                AND (provider_payment_intent IS NULL OR provider_payment_intent=$1)",
            )
            .bind(&intent.id)
            .bind(attempt.attempt_id)
            .execute(pool)
            .await?;
            if recorded.rows_affected() != 1 {
                return Err(StripeError.into());
            }
            (
                ProviderOutcome::Succeeded,
                // Charge creation can precede completion of card authentication.
                // Use the first verified observation of success as the upper bound.
                Some(observed_at),
            )
        }
        ("expired", "unpaid")
            if amount == attempt.amount_minor
                && currency == "THB"
                && session.expired_unpayable() =>
        {
            (ProviderOutcome::Expired, None)
        }
        _ => {
            return record_unresolved_inquiry(pool, attempt, observed_at).await;
        }
    };
    apply_payment_evidence(
        pool,
        &PaymentEvidence {
            source: EvidenceSource::Inquiry,
            event_key: event_id
                .map(str::to_owned)
                .unwrap_or_else(|| format!("stripe:{id}:{}", session.status)),
            provider: STRIPE_PROVIDER.into(),
            mode: STRIPE_MODE.into(),
            merchant_ref: attempt.merchant_ref.clone(),
            provider_ref: id.to_owned(),
            order_id: attempt.order_id,
            amount_minor: amount,
            currency,
            outcome,
            paid_at,
            observed_at,
        },
    )
    .await?;
    if outcome == ProviderOutcome::Expired {
        release_if_non_payable(pool, attempt.order_id, observed_at).await?;
    }
    Ok(())
}
