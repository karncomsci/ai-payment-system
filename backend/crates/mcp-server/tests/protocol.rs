//! T016 / T021 — contract tests against the built MCP server over real stdio.

use std::path::Path;

use ai_orchestrator::mcp::McpHost;
use application::{
    cart::update_cart_item,
    checkout::{ConfirmCheckout, PaymentMethod, confirm_checkout, issue_checkout_action},
    identity::{ChannelBinding, Session, VerifiedIdentity},
    payment_creation::PaymentJobClaim,
    quote::{QuoteRequest, create_quote},
};
use serde_json::{Value, json};
use sqlx::{ConnectOptions, PgPool};
use uuid::Uuid;

const ORIGIN: &str = "https://mock-shop.example.invalid";

struct Checkout {
    order_id: Uuid,
    confirmation_ref: Uuid,
    job_id: Uuid,
}

impl Checkout {
    fn arguments(&self) -> Value {
        json!({"order_id": self.order_id, "confirmation_ref": self.confirmation_ref})
    }

    fn claim(&self, attempts: i32) -> PaymentJobClaim {
        PaymentJobClaim {
            job_id: self.job_id,
            attempts,
        }
    }
}

async fn seed(pool: &PgPool) {
    sqlx::raw_sql(include_str!("../../../seeds/mock.sql"))
        .execute(pool)
        .await
        .unwrap();
}

async fn checkout(pool: &PgPool, method: PaymentMethod) -> Checkout {
    let variant: Uuid = sqlx::query_scalar("SELECT id FROM variants WHERE sku = 'tee-black-m'")
        .fetch_one(pool)
        .await
        .unwrap();
    let owner = Uuid::new_v4();
    let session_id: Uuid = sqlx::query_scalar(
        "INSERT INTO sessions (owner_id, channel, cookie_hash, expires_at)
         VALUES ($1, 'WEB', sha256(uuid_send($1)), now() + interval '1 hour') RETURNING id",
    )
    .bind(owner)
    .fetch_one(pool)
    .await
    .unwrap();
    let cart_id: Uuid = sqlx::query_scalar(
        "INSERT INTO carts (session_id, owner_id, channel) VALUES ($1, $2, 'WEB') RETURNING id",
    )
    .bind(session_id)
    .bind(owner)
    .fetch_one(pool)
    .await
    .unwrap();
    let address_id = sqlx::query_scalar(
        "INSERT INTO addresses (cart_id, owner_id, recipient, phone, address_line, postal_code, service_area)
         VALUES ($1, $2, 'Fixture buyer', '0812345678', 'Fixture address', '10110', 'bangkok') RETURNING id",
    )
    .bind(cart_id)
    .bind(owner)
    .fetch_one(pool)
    .await
    .unwrap();

    let session_id = session_id.to_string();
    let owner = owner.to_string();
    let now = std::time::SystemTime::now();
    let buyer = Session {
        id: &session_id,
        owner_id: &owner,
        binding: ChannelBinding::Web,
        expires_at: now + std::time::Duration::from_secs(60),
    };
    let principal = buyer
        .authorize(
            VerifiedIdentity {
                session_id: &session_id,
                binding: ChannelBinding::Web,
            },
            now,
        )
        .unwrap();

    let version = update_cart_item(pool, &principal, cart_id, variant, 2, 1)
        .await
        .unwrap();
    let quote = create_quote(
        pool,
        &principal,
        QuoteRequest {
            cart_id,
            cart_version: version,
            address_id,
            shipping_option: "STANDARD",
            coupon: None,
        },
        10,
    )
    .await
    .unwrap();
    let action_ref = issue_checkout_action(pool, &principal, quote.quote_id, quote.version, method)
        .await
        .unwrap();
    let order_id = confirm_checkout(
        pool,
        &principal,
        ConfirmCheckout {
            quote_id: quote.quote_id,
            quote_version: quote.version,
            action_ref,
            method,
        },
        15,
    )
    .await
    .unwrap()
    .order_id;

    let (confirmation_ref, job_id) = sqlx::query_as(
        "SELECT c.confirmation_ref, j.id FROM consents c
         JOIN payment_intents i ON i.consent_id = c.id
         JOIN outbox_jobs j ON j.business_key = i.id::text
         WHERE c.order_id = $1 AND j.kind = 'create_payment'",
    )
    .bind(order_id)
    .fetch_one(pool)
    .await
    .unwrap();
    Checkout {
        order_id,
        confirmation_ref,
        job_id,
    }
}

fn db_url(pool: &PgPool) -> String {
    pool.connect_options().to_url_lossy().to_string()
}

fn server() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_mcp-server"))
}

async fn call(
    host: &McpHost,
    name: &str,
    arguments: Value,
) -> Result<Value, ai_orchestrator::mcp::McpHostError> {
    let result = host
        .call_tool(name, arguments.as_object().unwrap().clone())
        .await?;
    assert_ne!(result.is_error, Some(true));
    Ok(result.structured_content.unwrap())
}

async fn provider_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM mock_provider_payments")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn initializes_and_searches_catalog_over_stdio_without_payment_authority(pool: PgPool) {
    seed(&pool).await;
    let purchase = checkout(&pool, PaymentMethod::Link).await;
    let agent = McpHost::catalog(server(), &db_url(&pool)).await.unwrap();
    assert_eq!(agent.protocol_version(), "2025-06-18");

    let tools = agent.list_tools().await.unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "search_products");
    assert_eq!(tools[0].input_schema["additionalProperties"], false);

    let response = call(&agent, "search_products", json!({"query": "crew-neck"}))
        .await
        .unwrap();
    let products = response["products"].as_array().unwrap();
    assert!(!products.is_empty());
    assert_eq!(products[0]["unit_price_minor"], 10_000);
    assert!(products[0].get("owner_id").is_none());

    for method in ["create_payment_link", "create_promptpay_qr"] {
        assert!(call(&agent, method, purchase.arguments()).await.is_err());
    }
    assert!(
        call(
            &agent,
            "search_products",
            json!({"query": "crew", "session_id": "forged"})
        )
        .await
        .is_err()
    );
    assert_eq!(provider_count(&pool).await, 0);
    agent.close().await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn payment_worker_requires_the_matching_committed_job_and_immutable_consent(pool: PgPool) {
    seed(&pool).await;
    let purchase = checkout(&pool, PaymentMethod::Link).await;
    let worker = McpHost::payment_worker(server(), &db_url(&pool), ORIGIN, purchase.claim(1))
        .await
        .unwrap();
    let tools = worker.list_tools().await.unwrap();
    assert_eq!(
        tools
            .iter()
            .map(|tool| tool.name.as_ref())
            .collect::<Vec<_>>(),
        ["create_payment_link", "create_promptpay_qr"]
    );
    for tool in tools {
        assert_eq!(
            tool.input_schema["required"],
            json!(["order_id", "confirmation_ref"])
        );
        assert_eq!(tool.input_schema["additionalProperties"], false);
    }

    let mut transaction = pool.begin().await.unwrap();
    sqlx::query(
        "UPDATE outbox_jobs SET state = 'PROCESSING', attempts = 1,
                 lease_until = statement_timestamp() + interval '5 minutes' WHERE id = $1",
    )
    .bind(purchase.job_id)
    .execute(&mut *transaction)
    .await
    .unwrap();
    assert!(
        call(&worker, "create_payment_link", purchase.arguments())
            .await
            .is_err()
    );
    assert_eq!(provider_count(&pool).await, 0);
    transaction.commit().await.unwrap();

    let wrong_job = McpHost::payment_worker(
        server(),
        &db_url(&pool),
        ORIGIN,
        PaymentJobClaim {
            job_id: Uuid::new_v4(),
            attempts: 1,
        },
    )
    .await
    .unwrap();
    assert!(
        call(&wrong_job, "create_payment_link", purchase.arguments())
            .await
            .is_err()
    );
    wrong_job.close().await.unwrap();

    assert!(
        call(&worker, "create_promptpay_qr", purchase.arguments())
            .await
            .is_err()
    );
    for invalid in [
        json!({"confirmation_ref": purchase.confirmation_ref}),
        json!({"order_id": purchase.order_id}),
        json!({"order_id": Uuid::new_v4(), "confirmation_ref": purchase.confirmation_ref}),
        json!({"order_id": purchase.order_id, "confirmation_ref": Uuid::new_v4()}),
        json!({"order_id": purchase.order_id, "confirmation_ref": purchase.confirmation_ref, "amount_minor": 1}),
    ] {
        assert!(call(&worker, "create_payment_link", invalid).await.is_err());
    }
    assert_eq!(provider_count(&pool).await, 0);

    let result = call(&worker, "create_payment_link", purchase.arguments())
        .await
        .unwrap();
    assert_eq!(result["amount_minor"], 21_500);
    assert_eq!(result["currency"], "THB");
    assert_eq!(result["mode"], "mock");
    assert_eq!(result["status"], "PENDING");
    assert!(result["checkout_url"].as_str().unwrap().starts_with(ORIGIN));
    assert!(result.get("qr_ref").is_none());
    assert_eq!(
        result,
        call(&worker, "create_payment_link", purchase.arguments())
            .await
            .unwrap()
    );
    assert_eq!(provider_count(&pool).await, 1);
    worker.close().await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn qr_returns_only_a_test_reference_and_stale_claims_cannot_create(pool: PgPool) {
    seed(&pool).await;
    let purchase = checkout(&pool, PaymentMethod::PromptpayQr).await;
    sqlx::query(
        "UPDATE outbox_jobs SET state = 'PROCESSING', attempts = 2,
                 lease_until = statement_timestamp() + interval '5 minutes' WHERE id = $1",
    )
    .bind(purchase.job_id)
    .execute(&pool)
    .await
    .unwrap();

    let stale = McpHost::payment_worker(server(), &db_url(&pool), ORIGIN, purchase.claim(1))
        .await
        .unwrap();
    assert!(
        call(&stale, "create_promptpay_qr", purchase.arguments())
            .await
            .is_err()
    );
    assert_eq!(provider_count(&pool).await, 0);
    stale.close().await.unwrap();

    let current = McpHost::payment_worker(server(), &db_url(&pool), ORIGIN, purchase.claim(2))
        .await
        .unwrap();
    let result = call(&current, "create_promptpay_qr", purchase.arguments())
        .await
        .unwrap();
    assert_eq!(result["method"], "PROMPTPAY_QR");
    assert_eq!(result["amount_minor"], 21_500);
    assert!(
        result["qr_ref"]
            .as_str()
            .unwrap()
            .starts_with("TEST-PROMPTPAY-")
    );
    assert!(result.get("checkout_url").is_none());
    assert_eq!(provider_count(&pool).await, 1);
    current.close().await.unwrap();
}
