//! T043 / T045 — LINE redelivery, concurrent duplicate webhooks, and same-button new-eventId
//! idempotency tests (FR-004, FR-005, FR-006, FR-008, E02, E03, E05, E07, E08, SC-003).

use std::time::{Duration as StdDuration, SystemTime};

use application::{
    cart::update_cart_item,
    checkout::{PaymentMethod, issue_checkout_action},
    identity::{ChannelBinding, Session, VerifiedIdentity},
    quote::{QuoteRequest, create_quote},
};
use chrono::Duration;
use serde_json::json;
use sqlx::{ConnectOptions, PgPool};
use tokio::sync::Barrier;
use uuid::Uuid;
use worker::{
    create_payment::{
        CreatePaymentConfig, CreatePaymentOutcome, McpPaymentGateway,
        process_next_create_payment_job,
    },
    line_chat::{LineChatOutcome, handle_line_event},
    line_inbox::{LineInboxOutcome, process_next_line_inbox_job},
};

const ORIGIN: &str = "https://mock-shop.example.invalid";
const LINE_DEST: &str = "U11111111111111111111111111111111";
const LINE_USER_A: &str = "Uaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const LINE_USER_B: &str = "Ubbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

async fn seed_line_quote_and_action(pool: &PgPool) -> (Uuid, Uuid, Uuid, Uuid) {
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
    .bind(LINE_USER_A)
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
         VALUES ($1, $2, 'LINE A', '0812345678', '123 Sukhumvit', '10110', 'bangkok')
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
        user_id: LINE_USER_A,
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

    (session_id, owner, quote.quote_id, action_ref)
}

async fn insert_inbox_event(
    pool: &PgPool,
    event_id: &str,
    user_id: &str,
    event_type: &str,
    text: Option<&str>,
    postback_data: Option<&str>,
) {
    sqlx::query(
        "INSERT INTO line_inbox (destination, webhook_event_id, payload)
         VALUES ($1, $2, $3)
         ON CONFLICT (destination, webhook_event_id) DO NOTHING",
    )
    .bind(LINE_DEST)
    .bind(event_id)
    .bind(json!({
        "event_type": event_type,
        "user_id": user_id,
        "timestamp": 1765872000000_i64,
        "reply_token": format!("reply-{event_id}"),
        "message_text": text,
        "postback_data": postback_data,
    }))
    .execute(pool)
    .await
    .unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn concurrent_same_webhook_and_new_event_id_for_same_button_create_exactly_one_order_and_provider_payment(
    pool: PgPool,
) {
    let (_session_id, _owner, _quote_id, action_ref) = seed_line_quote_and_action(&pool).await;
    let postback = format!("action_ref={action_ref}");

    // 1. Concurrent identical webhookEventId inserts -> strictly ONE line_inbox row.
    let barrier = Barrier::new(2);
    let ((), ()) = tokio::join!(
        async {
            barrier.wait().await;
            insert_inbox_event(
                &pool,
                "evt-same-1",
                LINE_USER_A,
                "postback",
                None,
                Some(&postback),
            )
            .await;
        },
        async {
            barrier.wait().await;
            insert_inbox_event(
                &pool,
                "evt-same-1",
                LINE_USER_A,
                "postback",
                None,
                Some(&postback),
            )
            .await;
        },
    );
    let inbox_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM line_inbox")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(inbox_rows, 1);

    // 2. Process first postback event -> creates order, reservation, intent, and create_payment job.
    let first_confirmed = std::sync::Arc::new(std::sync::Mutex::new(None));
    let capture = first_confirmed.clone();
    let pool_for_handler = pool.clone();
    let out1 = process_next_line_inbox_job(
        &pool,
        Duration::minutes(2),
        Duration::seconds(5),
        3,
        move |ctx| async move {
            let res = handle_line_event(&pool_for_handler, &ctx).await?;
            *capture.lock().unwrap() = Some(res);
            Ok(())
        },
    )
    .await
    .unwrap();
    assert!(matches!(out1, LineInboxOutcome::Processed { .. }));
    let Some(LineChatOutcome::OrderConfirmed {
        order_id: order1,
        payment_intent_id: intent1,
        idempotency_key: key1,
        ..
    }) = first_confirmed.lock().unwrap().clone()
    else {
        panic!("expected OrderConfirmed on first postback");
    };

    // 3. Deliver a NEW webhookEventId carrying the EXACT SAME button action_ref (E02/E03).
    insert_inbox_event(
        &pool,
        "evt-new-id-same-button",
        LINE_USER_A,
        "postback",
        None,
        Some(&postback),
    )
    .await;

    let second_confirmed = std::sync::Arc::new(std::sync::Mutex::new(None));
    let capture2 = second_confirmed.clone();
    let pool_for_handler2 = pool.clone();
    let out2 = process_next_line_inbox_job(
        &pool,
        Duration::minutes(2),
        Duration::seconds(5),
        3,
        move |ctx| async move {
            let res = handle_line_event(&pool_for_handler2, &ctx).await?;
            *capture2.lock().unwrap() = Some(res);
            Ok(())
        },
    )
    .await
    .unwrap();
    assert!(matches!(out2, LineInboxOutcome::Processed { .. }));
    let Some(LineChatOutcome::OrderConfirmed {
        order_id: order2,
        payment_intent_id: intent2,
        idempotency_key: key2,
        ..
    }) = second_confirmed.lock().unwrap().clone()
    else {
        panic!("expected idempotent OrderConfirmed on second event");
    };

    // Exact same order, intent, and idempotency_key!
    assert_eq!(order1, order2);
    assert_eq!(intent1, intent2);
    assert_eq!(key1, key2);

    // 4. Worker creates provider payment via real MCP stdio -> strictly ONE provider create.
    let mut mcp_bin = std::env::current_exe().unwrap();
    mcp_bin.pop();
    if mcp_bin.ends_with("deps") {
        mcp_bin.pop();
    }
    mcp_bin.push(format!("mcp-server{}", std::env::consts::EXE_SUFFIX));
    let db_url = pool.connect_options().to_url_lossy().to_string();
    let gateway = McpPaymentGateway::new(pool.clone(), mcp_bin, db_url, ORIGIN).unwrap();
    let created =
        process_next_create_payment_job(&pool, &gateway, &CreatePaymentConfig::new(ORIGIN))
            .await
            .unwrap();
    assert!(matches!(created, CreatePaymentOutcome::Recorded { .. }));
    assert_eq!(
        process_next_create_payment_job(&pool, &gateway, &CreatePaymentConfig::new(ORIGIN))
            .await
            .unwrap(),
        CreatePaymentOutcome::NoJob
    );

    let totals: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM orders),
                (SELECT count(*) FROM inventory_reservations),
                (SELECT count(*) FROM payment_intents),
                (SELECT count(*) FROM mock_provider_payments)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(totals, (1, 1, 1, 1));
}

#[sqlx::test(migrations = "../../migrations")]
async fn rejects_other_user_postback_qr_request_and_typed_confirm_text_without_side_effects(
    pool: PgPool,
) {
    let (_session_id, _owner, _quote_id, action_ref) = seed_line_quote_and_action(&pool).await;
    let postback = format!("action_ref={action_ref}");

    // 1. Another LINE user (LINE_USER_B) replays LINE_USER_A's postback action_ref -> Rejected!
    insert_inbox_event(
        &pool,
        "evt-other-user",
        LINE_USER_B,
        "postback",
        None,
        Some(&postback),
    )
    .await;
    // 2. LINE_USER_A asks for PromptPay QR -> RepliedText (no order).
    insert_inbox_event(
        &pool,
        "evt-qr-req",
        LINE_USER_A,
        "message",
        Some("ขอจ่าย PromptPay QR"),
        None,
    )
    .await;
    // 3. LINE_USER_A types "ยืนยัน" in chat -> RepliedText (no order).
    insert_inbox_event(
        &pool,
        "evt-typed-confirm",
        LINE_USER_A,
        "message",
        Some("ยืนยัน"),
        None,
    )
    .await;

    for _ in 0..3 {
        let pool_h = pool.clone();
        let outcome = process_next_line_inbox_job(
            &pool,
            Duration::minutes(2),
            Duration::seconds(5),
            3,
            move |ctx| async move {
                let res = handle_line_event(&pool_h, &ctx).await?;
                assert!(!matches!(res, LineChatOutcome::OrderConfirmed { .. }));
                Ok(())
            },
        )
        .await
        .unwrap();
        assert!(matches!(outcome, LineInboxOutcome::Processed { .. }));
    }

    let totals: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM orders),
                (SELECT count(*) FROM inventory_reservations),
                (SELECT count(*) FROM mock_provider_payments)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(totals, (0, 0, 0));
}
