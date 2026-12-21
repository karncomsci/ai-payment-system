use std::{
    env,
    error::Error,
    fs,
    time::{Duration, Instant},
};

use chrono::{Duration as ChronoDuration, Utc};
use infrastructure::{
    config::Config,
    jobs::{Job, JobKind, claim_outbox_job_of_kind, complete_job, recover_expired_leases},
    mock_payment::MockPaymentProvider,
};
use serde::Deserialize;
use sqlx::{PgPool, postgres::PgPoolOptions};
use uuid::Uuid;
use worker::{
    create_payment::{CreatePaymentConfig, McpPaymentGateway, process_next_create_payment_job},
    reconcile::{reconcile_admin_request, reconcile_due_orders},
};

#[cfg(test)]
mod test_harness;

#[derive(Deserialize)]
struct PaidNotificationPayload {
    #[allow(dead_code)]
    order_id: Uuid,
}

async fn process_paid_notifications(pool: &PgPool) {
    while let Ok(Some(job)) = claim_outbox_job_of_kind::<PaidNotificationPayload>(
        pool,
        JobKind::PaidNotification,
        ChronoDuration::minutes(2),
        5,
    )
    .await
    {
        let job: Job<PaidNotificationPayload> = job;
        let _ = complete_job(pool, "outbox_jobs", job.id).await;
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let _guard = Config::from_env()?;
    if env::args().nth(1).as_deref() == Some("--check-config") {
        return Ok(());
    }

    let database_url = env::var("DATABASE_URL")?;
    let origin = env::var("MOCK_CHECKOUT_ORIGIN")?;

    let executable =
        env::current_exe()?.with_file_name(format!("mcp-server{}", env::consts::EXE_SUFFIX));
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(&database_url)
        .await?;
    let gateway = McpPaymentGateway::new(pool.clone(), executable, database_url, &origin)?;
    let provider = MockPaymentProvider::new(pool.clone(), &origin)?;
    let create_config = CreatePaymentConfig::new(origin.clone());
    let stripe = infrastructure::stripe::Stripe::test(&origin);

    if let Some(path) = env::var_os("WORKER_READY_FILE") {
        fs::write(path, b"ready\n")?;
    }

    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let mut metrics_checked = Instant::now();
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        if metrics_checked.elapsed() >= Duration::from_secs(60) {
            metrics_checked = Instant::now();
            if let Ok(mut connection) = pool.acquire().await {
                match application::operations::snapshot(&mut connection).await {
                    Ok(metrics) if metrics.needs_attention() => {
                        eprintln!("operations_attention {metrics:?}");
                    }
                    Err(_) => eprintln!("Could not read operational metrics"),
                    Ok(_) => {}
                }
            }
        }
        if recover_expired_leases(&pool, "outbox_jobs").await.is_err() {
            eprintln!("Worker could not recover expired leases");
            continue;
        }

        // 1. Create payment via MCP stdio.
        if process_next_create_payment_job(&pool, &gateway, &create_config)
            .await
            .is_err()
        {
            eprintln!("Worker could not process payment creation");
        }

        // 2. Reconcile due orders and Stripe checkout sessions.
        if reconcile_admin_request(&pool, &provider).await.is_err() {
            eprintln!("Worker could not process admin reconciliation");
        }
        if reconcile_due_orders(&pool, &provider, Utc::now(), 32)
            .await
            .is_err()
        {
            eprintln!("Worker could not reconcile payments");
        }
        if let Some(stripe) = &stripe {
            if worker::stripe_checkout::process_stripe_jobs(&pool, stripe)
                .await
                .is_err()
            {
                eprintln!("Worker could not process Stripe checkout job");
            }
            if worker::stripe_checkout::reconcile_stripe_orders(&pool, stripe)
                .await
                .is_err()
            {
                eprintln!("Worker could not reconcile Stripe checkout");
            }
        }
        process_paid_notifications(&pool).await;
    }
}
