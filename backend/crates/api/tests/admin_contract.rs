use api::{
    ApiConfig, GoogleOAuthConfig,
    admin::{provision, set_admin_password},
    app,
};
use axum::{Router, body::Body};
use http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const ORIGIN: &str = "http://127.0.0.1:3100";

struct Reply {
    status: StatusCode,
    cookie: Option<String>,
    body: Value,
}

struct AdminSession {
    cookie: String,
    csrf: String,
}

async fn request(
    app: &Router,
    method: Method,
    path: &str,
    cookie: &str,
    csrf: &str,
    body: Value,
) -> Reply {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header(header::ORIGIN, ORIGIN)
                .header(header::COOKIE, cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .header("X-CSRF-Token", csrf)
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let cookie = response.headers().get(header::SET_COOKIE).map(|value| {
        let value = value.to_str().unwrap();
        if value.starts_with("admin_session=") {
            assert!(value.contains("HttpOnly; SameSite=Strict; Path=/api/v1/admin"));
        }
        value.split(';').next().unwrap().to_owned()
    });
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body = serde_json::from_slice(&bytes).unwrap();
    Reply {
        status,
        cookie,
        body,
    }
}

async fn login(pool: &PgPool, app: &Router, handle: &str, role: &str) -> AdminSession {
    let credential = provision(pool, handle, role).await.unwrap();
    let reply = request(
        app,
        Method::POST,
        "/api/v1/admin/login",
        "",
        "",
        json!({ "handle": handle, "credential": credential }),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["role"], role);
    AdminSession {
        cookie: reply.cookie.unwrap(),
        csrf: reply.body["csrf_token"].as_str().unwrap().into(),
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn denies_missing_wrong_role_and_expired_admin_sessions_without_mutating(pool: PgPool) {
    let app = app(pool.clone(), ApiConfig::mock_default());
    let support = login(&pool, &app, "support-agent", "SUPPORT").await;
    let owner = login(&pool, &app, "store-owner", "OWNER").await;
    for (cookie, csrf, status) in [
        ("session=customer", "", StatusCode::UNAUTHORIZED),
        (
            support.cookie.as_str(),
            support.csrf.as_str(),
            StatusCode::FORBIDDEN,
        ),
        (owner.cookie.as_str(), "incorrect", StatusCode::FORBIDDEN),
    ] {
        let reply = request(
            &app,
            Method::PUT,
            "/api/v1/admin/pricing",
            cookie,
            csrf,
            json!({}),
        )
        .await;
        assert_eq!(reply.status, status, "{}", reply.body);
    }
    sqlx::query(
        "UPDATE admin_sessions SET created_at = now() - interval '2 hours',
                                         expires_at = now() - interval '1 hour'
                WHERE admin_id = (SELECT id FROM admin_users WHERE handle = 'support-agent')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let expired = request(
        &app,
        Method::DELETE,
        "/api/v1/admin/session",
        &support.cookie,
        &support.csrf,
        json!({}),
    )
    .await;
    assert_eq!(expired.status, StatusCode::UNAUTHORIZED);
    let audit = request(
        &app,
        Method::GET,
        "/api/v1/admin/audit",
        &owner.cookie,
        "",
        Value::Null,
    )
    .await;
    assert_eq!(audit.status, StatusCode::OK, "{}", audit.body);
    let entries = audit.body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["actor_handle"], "store-owner");
    assert_eq!(entries[0]["actor_role"], "OWNER");
    assert_eq!(entries[0]["action"], "admin.login");
    assert!(entries[0]["created_at"].is_string());
    assert!(entries[0]["correlation_id"].is_string());
    let logout = request(
        &app,
        Method::DELETE,
        "/api/v1/admin/session",
        &owner.cookie,
        &owner.csrf,
        json!({}),
    )
    .await;
    assert_eq!(logout.status, StatusCode::OK);
    let reopened = request(
        &app,
        Method::GET,
        "/api/v1/admin/audit",
        &owner.cookie,
        "",
        Value::Null,
    )
    .await;
    assert_eq!(reopened.status, StatusCode::UNAUTHORIZED);
}

async fn guest(app: &Router) -> AdminSession {
    let reply = request(app, Method::POST, "/api/v1/sessions", "", "", json!({})).await;
    assert_eq!(reply.status, StatusCode::CREATED);
    AdminSession {
        cookie: reply.cookie.unwrap(),
        csrf: reply.body["csrf_token"].as_str().unwrap().into(),
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn admin_session_survives_multiple_api_instances_on_the_hosted_demo(pool: PgPool) {
    let config = ApiConfig {
        csrf_key: Some([42; 32]),
        line_routes_enabled: false,
        ..ApiConfig::mock_default()
    };
    let first = app(pool.clone(), config.clone());
    let second = app(pool.clone(), config);
    let owner = login(&pool, &first, "hosted-owner", "OWNER").await;
    let logout = request(
        &second,
        Method::DELETE,
        "/api/v1/admin/session",
        &owner.cookie,
        &owner.csrf,
        Value::Null,
    )
    .await;
    assert_eq!(logout.status, StatusCode::OK);

    let line = second
        .oneshot(
            Request::post("/api/v1/line/webhook")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(line.status(), StatusCode::NOT_FOUND);
}

async fn two_shirt_quote(app: &Router, guest: &AdminSession, variant_id: &str) -> Value {
    let cart = request(
        app,
        Method::GET,
        "/api/v1/cart",
        &guest.cookie,
        "",
        Value::Null,
    )
    .await;
    let added = request(
        app, Method::POST, "/api/v1/cart/items", &guest.cookie, &guest.csrf,
        json!({ "variant_id": variant_id, "quantity": 2, "expected_version": cart.body["version"] }),
    ).await;
    assert_eq!(added.status, StatusCode::OK, "{}", added.body);
    let address = request(
        app,
        Method::POST,
        "/api/v1/addresses",
        &guest.cookie,
        &guest.csrf,
        json!({
            "cart_id": cart.body["cart_id"], "recipient": "Demo Buyer", "phone": "0812345678",
            "address": "123 Example Road", "postal_code": "10110"
        }),
    )
    .await;
    assert_eq!(address.status, StatusCode::CREATED, "{}", address.body);
    let quote = request(
        app,
        Method::POST,
        "/api/v1/checkout/quote",
        &guest.cookie,
        &guest.csrf,
        json!({
            "cart_id": cart.body["cart_id"], "cart_version": added.body["version"],
            "address_ref": address.body["address_ref"], "shipping_option": "STANDARD"
        }),
    )
    .await;
    assert_eq!(quote.status, StatusCode::OK, "{}", quote.body);
    quote.body
}

#[sqlx::test(migrations = "../../migrations")]
async fn support_claim_is_exclusive_and_reply_is_only_visible_to_the_requester(pool: PgPool) {
    let app = app(pool.clone(), ApiConfig::mock_default());
    let customer = guest(&app).await;
    let other = guest(&app).await;
    let first = login(&pool, &app, "support-one", "SUPPORT").await;
    let second = login(&pool, &app, "support-two", "SUPPORT").await;
    for _ in 0..2 {
        let reply = request(
            &app,
            Method::POST,
            "/api/v1/handoff",
            &customer.cookie,
            &customer.csrf,
            json!({}),
        )
        .await;
        assert_eq!(reply.status, StatusCode::ACCEPTED);
    }
    let queue = request(
        &app,
        Method::GET,
        "/api/v1/admin/handoff",
        &first.cookie,
        "",
        Value::Null,
    )
    .await;
    assert_eq!(queue.status, StatusCode::OK, "{}", queue.body);
    assert_eq!(queue.body["tickets"].as_array().unwrap().len(), 1);
    let id = queue.body["tickets"][0]["id"].as_str().unwrap();
    let claim = format!("/api/v1/admin/handoff/{id}/claim");
    let close = format!("/api/v1/admin/handoff/{id}/close");
    let (one, two) = tokio::join!(
        request(
            &app,
            Method::POST,
            &claim,
            &first.cookie,
            &first.csrf,
            json!({})
        ),
        request(
            &app,
            Method::POST,
            &claim,
            &second.cookie,
            &second.csrf,
            json!({})
        ),
    );
    let (assignee, other_staff) = if one.status == StatusCode::OK {
        assert_eq!(two.status, StatusCode::NOT_FOUND, "{}", two.body);
        (&first, &second)
    } else {
        assert_eq!(two.status, StatusCode::OK, "{}", two.body);
        assert_eq!(one.status, StatusCode::NOT_FOUND, "{}", one.body);
        (&second, &first)
    };
    for (staff, status) in [
        (other_staff, StatusCode::NOT_FOUND),
        (assignee, StatusCode::OK),
    ] {
        let reply = request(
            &app,
            Method::POST,
            &close,
            &staff.cookie,
            &staff.csrf,
            json!({ "response": "The shop has reviewed your question." }),
        )
        .await;
        assert_eq!(reply.status, status, "{}", reply.body);
    }
    let mine = request(
        &app,
        Method::GET,
        "/api/v1/handoff",
        &customer.cookie,
        "",
        Value::Null,
    )
    .await;
    let theirs = request(
        &app,
        Method::GET,
        "/api/v1/handoff",
        &other.cookie,
        "",
        Value::Null,
    )
    .await;
    assert_eq!(mine.body["tickets"][0]["state"], "CLOSED");
    assert_eq!(
        mine.body["tickets"][0]["response"],
        "The shop has reviewed your question."
    );
    assert_eq!(theirs.body["tickets"], json!([]));
}

#[sqlx::test(migrations = "../../migrations")]
async fn changes_mock_agent_order_and_falls_back_only_when_enabled(pool: PgPool) {
    let app = app(
        pool.clone(),
        ApiConfig {
            mock_quota_exhausted: true,
            ..ApiConfig::mock_default()
        },
    );
    let owner = login(&pool, &app, "assistant-owner", "OWNER").await;
    let operations = login(&pool, &app, "ops-user", "OPERATIONS").await;
    let guest = guest(&app).await;
    let settings = |version, fallback| {
        json!({
            "version": version,
            "provider_order": ["google_antigravity", "codex", "claude_code"],
            "automatic_fallback": fallback,
            "provider_models": {
                "claude_code": "opus",
                "codex": "gpt-5",
                "google_antigravity": "gemini-2.5-flash",
            },
        })
    };
    let denied = request(
        &app,
        Method::PUT,
        "/api/v1/admin/assistant",
        &operations.cookie,
        &operations.csrf,
        settings(0, false),
    )
    .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN);
    let mut invalid = settings(0, false);
    invalid["provider_models"]["codex"] = json!("unsupported-model");
    let rejected = request(
        &app,
        Method::PUT,
        "/api/v1/admin/assistant",
        &owner.cookie,
        &owner.csrf,
        invalid,
    )
    .await;
    assert_eq!(
        rejected.status,
        StatusCode::BAD_REQUEST,
        "{}",
        rejected.body
    );
    for (version, fallback) in [(0, false), (1, true)] {
        let saved = request(
            &app,
            Method::PUT,
            "/api/v1/admin/assistant",
            &owner.cookie,
            &owner.csrf,
            settings(version, fallback),
        )
        .await;
        assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
        assert_eq!(saved.body, settings(version + 1, fallback));
        let reply = request(
            &app, Method::POST, "/api/v1/chat/messages", &guest.cookie, &guest.csrf,
            json!({ "client_message_id": format!("turn-{version}"), "text": "cart", "language": "en" }),
        ).await;
        assert_eq!(reply.status, StatusCode::ACCEPTED, "{}", reply.body);
        let reply: String =
            sqlx::query_scalar("SELECT body FROM chat_messages WHERE client_message_id = $1")
                .bind(format!("assistant:turn-{version}"))
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(reply.contains("current cart"), fallback);
        assert_eq!(reply.contains("I sent your question to staff"), !fallback);
    }
    let loaded = request(
        &app,
        Method::GET,
        "/api/v1/admin/assistant",
        &owner.cookie,
        "",
        Value::Null,
    )
    .await;
    assert_eq!(loaded.status, StatusCode::OK, "{}", loaded.body);
    assert_eq!(loaded.body, settings(2, true));
    let tickets = request(
        &app,
        Method::GET,
        "/api/v1/handoff",
        &guest.cookie,
        "",
        Value::Null,
    )
    .await;
    assert_eq!(tickets.body["tickets"].as_array().unwrap().len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn publishes_versioned_rules_and_preserves_reserved_inventory(pool: PgPool) {
    sqlx::raw_sql(include_str!("../../../seeds/mock.sql"))
        .execute(&pool)
        .await
        .unwrap();
    let app = app(pool.clone(), ApiConfig::mock_default());
    let admin = login(&pool, &app, "catalog-admin", "CATALOG").await;
    let response = request(
        &app,
        Method::GET,
        "/api/v1/admin/catalog",
        &admin.cookie,
        "",
        Value::Null,
    )
    .await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.body);
    let tee = response.body["variants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|variant| variant["sku"] == "tee-black-m")
        .unwrap();
    let variant_id = tee["id"].as_str().unwrap();
    let first_buyer = guest(&app).await;
    let quote = two_shirt_quote(&app, &first_buyer, variant_id).await;
    let link = quote["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|action| action["method"] == "LINK")
        .unwrap();
    let confirmed = request(
        &app,
        Method::POST,
        "/api/v1/checkout/confirm",
        &first_buyer.cookie,
        &first_buyer.csrf,
        json!({
            "quote_id": quote["quote_id"], "quote_version": quote["version"],
            "action_ref": link["action_ref"], "method": "LINK",
        }),
    )
    .await;
    assert_eq!(confirmed.status, StatusCode::OK, "{}", confirmed.body);
    assert_eq!(confirmed.body["amount_minor"], 21_500);
    let path = format!("/api/v1/admin/catalog/variants/{variant_id}");
    let update = |expected| {
        json!({
            "unit_price_minor": 11000, "expected_unit_price_minor": 10000,
            "available": 7, "expected_available": expected
        })
    };
    for (expected, status) in [(5, StatusCode::CONFLICT), (3, StatusCode::OK)] {
        let reply = request(
            &app,
            Method::PUT,
            &path,
            &admin.cookie,
            &admin.csrf,
            update(expected),
        )
        .await;
        assert_eq!(reply.status, status, "{}", reply.body);
    }
    let inventory = sqlx::query_as::<_, (i32, i32, i32, i64)>(
        "SELECT i.available, i.reserved, i.sold, v.unit_price_minor FROM inventory i
         JOIN variants v ON v.id = i.variant_id WHERE v.sku = 'tee-black-m'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(inventory, (7, 2, 0, 11000));
    let rule = json!({
        "version": 1,
        "change": {
            "kind": "shipping", "shipping_option": "STANDARD", "service_area": "bangkok",
            "fee_minor": 4200
        }
    });
    for status in [StatusCode::OK, StatusCode::CONFLICT] {
        let reply = request(
            &app,
            Method::PUT,
            "/api/v1/admin/pricing",
            &admin.cookie,
            &admin.csrf,
            rule.clone(),
        )
        .await;
        assert_eq!(reply.status, status, "{}", reply.body);
    }
    let fees: Vec<i64> =
        sqlx::query_scalar("SELECT fee_minor FROM shipping_rules ORDER BY rule_version")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(fees, [3500, 4200]);
    let promotion_sets: Vec<i64> = sqlx::query_scalar(
        "SELECT count(*) FROM promotion_variants JOIN promotions ON promotions.id = promotion_id
         GROUP BY rule_version ORDER BY rule_version",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(promotion_sets.len(), 2);
    assert_eq!(promotion_sets[0], promotion_sets[1]);
    let later_buyer = guest(&app).await;
    let later_quote = two_shirt_quote(&app, &later_buyer, variant_id).await;
    assert_eq!(later_quote["amount_minor"], 24_200);
    let original = request(
        &app,
        Method::GET,
        &format!(
            "/api/v1/orders/{}",
            confirmed.body["order_id"].as_str().unwrap()
        ),
        &first_buyer.cookie,
        "",
        Value::Null,
    )
    .await;
    assert_eq!(original.status, StatusCode::OK);
    assert_eq!(original.body["amount_minor"], 21_500);
}

#[sqlx::test(migrations = "../../migrations")]
async fn admin_can_sign_in_with_password_after_replacing_generated_credential(pool: PgPool) {
    let app = app(pool.clone(), ApiConfig::mock_default());
    let generated = provision(&pool, "password-owner", "OWNER").await.unwrap();
    set_admin_password(&pool, "password-owner", "fresh-passphrase-42")
        .await
        .unwrap();

    for credential in [generated.as_str(), "wrong-passphrase-42"] {
        let rejected = request(
            &app,
            Method::POST,
            "/api/v1/admin/login",
            "",
            "",
            json!({ "handle": "password-owner", "credential": credential }),
        )
        .await;
        assert_eq!(
            rejected.status,
            StatusCode::UNAUTHORIZED,
            "{}",
            rejected.body
        );
    }

    let accepted = request(
        &app,
        Method::POST,
        "/api/v1/admin/login",
        "",
        "",
        json!({ "handle": "password-owner", "credential": "fresh-passphrase-42" }),
    )
    .await;
    assert_eq!(accepted.status, StatusCode::OK, "{}", accepted.body);
    assert_eq!(accepted.body["role"], "OWNER");
    assert!(accepted.cookie.is_some());

    let stored: String =
        sqlx::query_scalar("SELECT password_hash FROM admin_users WHERE handle = 'password-owner'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(stored.starts_with("pbkdf2_sha256$"));
    assert!(!stored.contains("fresh-passphrase-42"));

    assert!(
        set_admin_password(&pool, "missing-admin", "fresh-passphrase-42")
            .await
            .is_err()
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn google_oauth_routes_report_availability_and_guard_state(pool: PgPool) {
    let disabled = app(pool.clone(), ApiConfig::mock_default());
    let availability = request(
        &disabled,
        Method::GET,
        "/api/v1/admin/oauth/google",
        "",
        "",
        Value::Null,
    )
    .await;
    assert_eq!(availability.status, StatusCode::OK);
    assert_eq!(availability.body, json!({ "enabled": false }));

    let start = disabled
        .clone()
        .oneshot(
            Request::get("/api/v1/admin/oauth/google/start")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(start.status(), StatusCode::FOUND);
    assert_eq!(
        start.headers().get(header::LOCATION).unwrap(),
        "http://127.0.0.1:3100/admin?login_error=google_unavailable"
    );

    let callback = disabled
        .clone()
        .oneshot(
            Request::get("/api/v1/admin/oauth/google/callback?code=abc&state=unexpected")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(callback.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        callback.headers().get(header::LOCATION).unwrap(),
        "http://127.0.0.1:3100/admin?login_error=google_state"
    );
    let cleared = callback
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(cleared.starts_with("admin_oauth_state=; HttpOnly; SameSite=Lax"));
    assert!(cleared.contains("Path=/api/v1/admin/oauth/google"));
    assert!(cleared.contains("Max-Age=0"));

    let enabled = app(
        pool,
        ApiConfig {
            google_oauth: Some(GoogleOAuthConfig {
                client_id: "client-id.apps.googleusercontent.com".into(),
                client_secret: "server-secret".into(),
                redirect_uri: "https://shop.example/api/v1/admin/oauth/google/callback".into(),
                admin_emails: vec![("owner@example.com".into(), "store-owner".into())],
            }),
            ..ApiConfig::mock_default()
        },
    );
    let available = request(
        &enabled,
        Method::GET,
        "/api/v1/admin/oauth/google",
        "",
        "",
        Value::Null,
    )
    .await;
    assert_eq!(available.body, json!({ "enabled": true }));

    let start = enabled
        .clone()
        .oneshot(
            Request::get("/api/v1/admin/oauth/google/start")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(start.status(), StatusCode::FOUND);
    let location = start
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(location.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
    assert!(location.contains("client_id=client-id.apps.googleusercontent.com"));
    assert!(location.contains(
        "redirect_uri=https%3A%2F%2Fshop.example%2Fapi%2Fv1%2Fadmin%2Foauth%2Fgoogle%2Fcallback"
    ));
    assert!(location.contains("scope=openid+email+profile"));
    let state_cookie = start
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(state_cookie.starts_with("admin_oauth_state="));
    assert!(state_cookie.contains("HttpOnly; SameSite=Lax; Path=/api/v1/admin/oauth/google"));
    let state = state_cookie
        .split(';')
        .next()
        .unwrap()
        .trim_start_matches("admin_oauth_state=");

    let denied = enabled
        .oneshot(
            Request::get(format!(
                "/api/v1/admin/oauth/google/callback?error=access_denied&state={state}"
            ))
            .header(header::COOKIE, format!("admin_oauth_state={state}"))
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        denied.headers().get(header::LOCATION).unwrap(),
        "http://127.0.0.1:3100/admin?login_error=google_denied"
    );
}
