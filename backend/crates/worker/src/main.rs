use std::{
    env,
    error::Error,
    fs,
    time::{Duration, Instant},
};

use chrono::{Duration as ChronoDuration, Utc};
use infrastructure::{
    config::{Config, LineMode},
    jobs::{Job, JobKind, claim_outbox_job_of_kind, complete_job, recover_expired_leases},
    line_client::{AnyLineClient, HttpLineClient, MockLineClient},
    mock_payment::MockPaymentProvider,
};
use serde::Deserialize;
use serde_json::json;
use sqlx::{PgPool, postgres::PgPoolOptions};
use uuid::Uuid;
use worker::{
    create_payment::{CreatePaymentConfig, McpPaymentGateway, process_next_create_payment_job},
    line_chat::handle_line_event_and_deliver,
    line_delivery::{LineDeliveryConfig, process_next_line_delivery_job},
    line_inbox::process_next_line_inbox_job,
    reconcile::{reconcile_admin_request, reconcile_due_orders},
};

#[cfg(test)]
mod test_harness;

#[derive(Deserialize)]
struct PaidNotificationPayload {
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
        let line_target: Option<(String, String)> = sqlx::query_as(
            "SELECT s.line_destination, s.line_user_id
             FROM orders o
             JOIN carts c ON c.id = o.cart_id
             JOIN sessions s ON s.id = c.session_id
             WHERE o.id = $1
               AND o.channel = 'LINE'
               AND s.channel = 'LINE'
               AND s.line_destination IS NOT NULL
               AND s.line_user_id IS NOT NULL",
        )
        .bind(job.payload.order_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten();

        if let Some((destination, user_id)) = line_target {
            let delivery_key = format!("line-paid:{}", job.payload.order_id);
            let _ = sqlx::query(
                "INSERT INTO outbox_jobs (kind, business_key, payload)
                 VALUES ('delivery_message', $1, $2)
                 ON CONFLICT (kind, business_key) DO NOTHING",
            )
            .bind(&delivery_key)
            .bind(json!({
                "order_id": job.payload.order_id,
                "destination": destination,
                "user_id": user_id,
                "reply_token": Option::<String>::None,
                "retry_key": Uuid::new_v4(),
            }))
            .execute(pool)
            .await;
        }
        let _ = complete_job(pool, "outbox_jobs", job.id).await;
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let guard = Config::from_env()?;
    if env::args().nth(1).as_deref() == Some("--check-config") {
        return Ok(());
    }

    let database_url = env::var("DATABASE_URL")?;
    let origin = env::var("MOCK_CHECKOUT_ORIGIN")?;
    let liff_id = env::var("LINE_LIFF_ID")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    let line_client = match guard.line_mode() {
        LineMode::Real => {
            let token = env::var("LINE_CHANNEL_ACCESS_TOKEN")?;
            AnyLineClient::Http(HttpLineClient::new(token))
        }
        LineMode::Fixtures => AnyLineClient::Mock(MockLineClient::new()),
    };

    let executable =
        env::current_exe()?.with_file_name(format!("mcp-server{}", env::consts::EXE_SUFFIX));
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(&database_url)
        .await?;
    let gateway = McpPaymentGateway::new(pool.clone(), executable, database_url, &origin)?;
    let provider = MockPaymentProvider::new(pool.clone(), &origin)?;
    let create_config = CreatePaymentConfig::new(origin.clone());
    let delivery_config = LineDeliveryConfig::new(origin.clone());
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
        let _ = recover_expired_leases(&pool, "line_inbox").await;
        if recover_expired_leases(&pool, "outbox_jobs").await.is_err() {
            eprintln!("Worker could not recover expired leases");
            continue;
        }

        // 1. Drain verified LINE webhook inbox events.
        loop {
            let pool_ref = pool.clone();
            let client_ref = line_client.clone();
            let origin_ref = origin.clone();
            let liff_ref = liff_id.clone();
            match process_next_line_inbox_job(
                &pool,
                ChronoDuration::minutes(2),
                ChronoDuration::seconds(10),
                5,
                move |ctx| async move {
                    handle_line_event_and_deliver(
                        &pool_ref,
                        &ctx,
                        &client_ref,
                        &origin_ref,
                        liff_ref.as_deref(),
                    )
                    .await
                },
            )
            .await
            {
                Ok(worker::line_inbox::LineInboxOutcome::Processed { .. }) => continue,
                Ok(_) => break,
                Err(_) => {
                    eprintln!("Worker could not process LINE inbox job");
                    break;
                }
            }
        }

        // 2. Create payment via MCP stdio BEFORE delivering LINE link messages.
        if process_next_create_payment_job(&pool, &gateway, &create_config)
            .await
            .is_err()
        {
            eprintln!("Worker could not process payment creation");
        }

        // 3. Reconcile due orders and convert LINE `paid_notification` into `delivery_message`.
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

        // 4. Deliver outbound LINE messages (reply once -> fallback push with X-Line-Retry-Key).
        while let Ok(worker::line_delivery::LineDeliveryOutcome::Delivered { .. }) =
            process_next_line_delivery_job(&pool, &line_client, &delivery_config, Utc::now()).await
        {
        }
    }
}
