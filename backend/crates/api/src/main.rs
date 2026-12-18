use std::{env, error::Error};

use api::{ApiConfig, app, health};
use infrastructure::config::{Config, LineMode};
use sqlx::postgres::PgPoolOptions;
use tokio::net::TcpListener;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let guard = Config::from_env()?;
    let mut args = env::args().skip(1);
    let command = args.next();
    if command.as_deref() == Some("--check-config") {
        return Ok(());
    }

    // Migrations use PostgreSQL session locks, so prefer the direct connection
    // when the hosting integration also provides a transaction-pooled URL.
    let router = if let Ok(database_url) =
        env::var("DATABASE_URL_UNPOOLED").or_else(|_| env::var("DATABASE_URL"))
    {
        let pool = PgPoolOptions::new()
            .max_connections(16)
            .connect(&database_url)
            .await?;
        sqlx::migrate!("../../migrations").run(&pool).await?;
        if command.as_deref() == Some("--provision-admin") {
            let handle = args.next().ok_or("An admin handle is required")?;
            let role = args.next().ok_or("An admin role is required")?;
            if args.next().is_some() {
                return Err("Expected --provision-admin HANDLE ROLE".into());
            }
            let credential = api::admin::provision(&pool, &handle, &role).await?;
            println!("{credential}");
            return Ok(());
        }
        if command.as_deref() == Some("--set-admin-password") {
            let handle = args.next().ok_or("An admin handle is required")?;
            let password = args.next().ok_or("A password is required")?;
            if args.next().is_some() {
                return Err("Expected --set-admin-password HANDLE PASSWORD".into());
            }
            api::admin::set_admin_password(&pool, &handle, &password).await?;
            println!("Admin password updated");
            return Ok(());
        }
        if env::var("SEED_MOCK_CATALOG").as_deref() == Ok("true") {
            let mut tx = pool.begin().await?;
            sqlx::raw_sql(include_str!("../../../seeds/mock.sql"))
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        }
        let mut config = ApiConfig::mock_default();
        if let Ok(origin) = env::var("WEB_ALLOWED_ORIGIN") {
            config.allowed_origin = origin;
        }
        if let Ok(origin) = env::var("MOCK_CHECKOUT_ORIGIN") {
            config.checkout_origin = origin;
        }
        if let Ok(secure) = env::var("SESSION_COOKIE_SECURE") {
            config.secure_cookies = secure.eq_ignore_ascii_case("true");
        }
        if let Some(secret) = env::var("APP_CSRF_SECRET")
            .ok()
            .filter(|secret| !secret.is_empty())
        {
            if secret.len() < 32 {
                return Err("APP_CSRF_SECRET must be at least 32 bytes".into());
            }
            config.csrf_key = Some(api::session::sha256_bytes(secret.as_bytes()));
        }
        config.line_routes_enabled = env::var("LINE_ROUTES_ENABLED").as_deref() != Ok("false");
        config.mock_quota_exhausted =
            env::var("MOCK_PRIMARY_QUOTA_EXHAUSTED").as_deref() == Ok("true");
        config.codex_agent_enabled = env::var("CODEX_AGENT_ENABLED").as_deref() == Ok("true")
            && env::var("CODEX_AUTOMATION_VERIFIED").as_deref() == Ok("true")
            && api::codex_cli_logged_in();
        if guard.line_mode() == LineMode::Real {
            config.line.real_mode = true;
            if let Ok(secret) = env::var("LINE_CHANNEL_SECRET") {
                config.line.channel_secret = secret;
            }
            if let Ok(dest) = env::var("LINE_DESTINATION") {
                config.line.destination = dest;
            }
            if let Ok(login_id) = env::var("LINE_LOGIN_CHANNEL_ID") {
                config.line.login_channel_id = login_id;
            }
        }
        if let Ok(liff_id) = env::var("LINE_LIFF_ID")
            && !liff_id.trim().is_empty()
        {
            config.line.liff_id = Some(liff_id.trim().to_owned());
        }
        if let (Ok(handle), Ok(password)) = (env::var("USER_ADMIN"), env::var("PASS_ADMIN")) {
            let handle = handle.trim();
            let password = password.trim();
            if !handle.is_empty() && !password.is_empty() {
                api::admin::ensure_env_admin(&pool, handle, password)
                    .await
                    .map_err(|error| std::io::Error::other(error.to_string()))?;
            }
        }
        app(pool, config)
    } else {
        if matches!(
            command.as_deref(),
            Some("--provision-admin" | "--set-admin-password")
        ) {
            return Err("DATABASE_URL is required to manage an admin".into());
        }
        health::routes()
    };

    let address = env::var("API_BIND_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let listener = TcpListener::bind(address).await?;
    axum::serve(listener, router).await?;
    Ok(())
}
