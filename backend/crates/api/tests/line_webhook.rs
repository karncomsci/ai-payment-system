//! T038 / T041 — LINE webhook contract tests with signed fixtures (FR-003, FR-008, E03, E08, E09, E10).

use api::{ApiConfig, app, line_webhook::sign_line_body};
use axum::body::Body;
use http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::Value;
use sqlx::PgPool;
use tower::ServiceExt;

const EMPTY_BATCH: &[u8] = include_bytes!("fixtures/line/empty_batch.json");
const USER_TEXT: &[u8] = include_bytes!("fixtures/line/user_text_message.json");
const MIXED_BATCH: &[u8] = include_bytes!("fixtures/line/mixed_batch_old_new_group.json");
const WRONG_DEST: &[u8] = include_bytes!("fixtures/line/wrong_destination.json");

async fn send_webhook(
    pool: &PgPool,
    raw_body: Vec<u8>,
    signatures: &[&str],
) -> (StatusCode, Value) {
    let config = ApiConfig::mock_default();
    let router = app(pool.clone(), config);
    let mut req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/line/webhook")
        .header(header::CONTENT_TYPE, "application/json");
    for sig in signatures {
        req = req.header("X-Line-Signature", *sig);
    }
    let response = router
        .oneshot(req.body(Body::from(raw_body)).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let json: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, json)
}

async fn inbox_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM line_inbox")
        .fetch_one(pool)
        .await
        .unwrap()
}

fn assert_error_shape(val: &Value) {
    let obj = val.as_object().expect("error JSON object");
    assert_eq!(obj.len(), 4, "Error schema has additionalProperties: false");
    assert!(obj["code"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(obj["message"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(obj["retryable"].is_boolean());
    assert!(
        obj["correlation_id"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn rejects_missing_invalid_multiple_or_whitespace_tampered_signatures_before_json_parsing(
    pool: PgPool,
) {
    let secret = ApiConfig::mock_default().line.channel_secret;
    let valid_sig = sign_line_body(&secret, USER_TEXT);

    // 1. Missing X-Line-Signature -> 401
    let (status, body) = send_webhook(&pool, USER_TEXT.to_vec(), &[]).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_error_shape(&body);

    // 2. Multiple X-Line-Signature headers -> 401
    let (status, body) = send_webhook(&pool, USER_TEXT.to_vec(), &[&valid_sig, &valid_sig]).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_error_shape(&body);

    // 3. Invalid Base64 -> 401
    let (status, body) = send_webhook(&pool, USER_TEXT.to_vec(), &["not-base64!!!"]).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_error_shape(&body);

    // 4. Wrong secret + INVALID JSON body -> must return 401 BEFORE JSON parsing (not 400!)
    let bad_sig = sign_line_body("wrong-secret", b"{invalid-json");
    let (status, body) = send_webhook(&pool, b"{invalid-json".to_vec(), &[&bad_sig]).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_error_shape(&body);

    // 5. Raw body whitespace modified after signing (single trailing space) -> 401
    let mut tampered = USER_TEXT.to_vec();
    tampered.push(b' ');
    let (status, body) = send_webhook(&pool, tampered, &[&valid_sig]).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_error_shape(&body);

    assert_eq!(inbox_count(&pool).await, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn accepts_empty_batch_and_rejects_wrong_destination_with_zero_inbox_rows(pool: PgPool) {
    let secret = ApiConfig::mock_default().line.channel_secret;

    let empty_sig = sign_line_body(&secret, EMPTY_BATCH);
    let (status, _) = send_webhook(&pool, EMPTY_BATCH.to_vec(), &[&empty_sig]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(inbox_count(&pool).await, 0);

    let wrong_sig = sign_line_body(&secret, WRONG_DEST);
    let (status, body) = send_webhook(&pool, WRONG_DEST.to_vec(), &[&wrong_sig]).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_error_shape(&body);
    assert_eq!(inbox_count(&pool).await, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn deduplicates_mixed_old_and_new_events_ignores_groups_and_ignores_redelivery_flag(
    pool: PgPool,
) {
    let secret = ApiConfig::mock_default().line.channel_secret;

    // First deliver single user message (event 1).
    let sig1 = sign_line_body(&secret, USER_TEXT);
    let (status, body) = send_webhook(&pool, USER_TEXT.to_vec(), &[&sig1]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["accepted"], 1);
    assert_eq!(inbox_count(&pool).await, 1);

    // Next deliver mixed batch containing:
    // - duplicate event 1 with isRedelivery=false (must NOT duplicate!)
    // - group message event 2 (must be ignored!)
    // - new user postback event 3 (must be accepted!)
    let sig2 = sign_line_body(&secret, MIXED_BATCH);
    let (status, body) = send_webhook(&pool, MIXED_BATCH.to_vec(), &[&sig2]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["accepted"], 1);
    assert_eq!(inbox_count(&pool).await, 2);

    // Re-delivering mixed batch again returns 200 OK with 0 new inbox rows.
    let (status, body) = send_webhook(&pool, MIXED_BATCH.to_vec(), &[&sig2]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["accepted"], 0);
    assert_eq!(inbox_count(&pool).await, 2);

    // Verify no group event ID was persisted.
    let group_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM line_inbox WHERE webhook_event_id = '01JLINEGROUPMSG00000000002'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(group_rows, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn returns_5xx_when_durable_inbox_commit_fails(pool: PgPool) {
    // Install a temporary trigger that forces INSERT on line_inbox to fail.
    sqlx::raw_sql(
        "CREATE FUNCTION fail_line_inbox_insert() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN RAISE EXCEPTION 'simulated storage outage'; END;
         $$;
         CREATE TRIGGER trg_fail_line_inbox BEFORE INSERT ON line_inbox
         FOR EACH ROW EXECUTE FUNCTION fail_line_inbox_insert();",
    )
    .execute(&pool)
    .await
    .unwrap();

    let secret = ApiConfig::mock_default().line.channel_secret;
    let sig = sign_line_body(&secret, USER_TEXT);
    let (status, body) = send_webhook(&pool, USER_TEXT.to_vec(), &[&sig]).await;
    assert!(status.is_server_error(), "expected 5xx, got {status}");
    assert_error_shape(&body);
    assert_eq!(body["retryable"], true);
    assert_eq!(inbox_count(&pool).await, 0);
}
