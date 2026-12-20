use std::{env, error::Error};

use api::{ApiConfig, app, health};
use infrastructure::config::{Config, LineMode};
use sqlx::postgres::PgPoolOptions;
use tokio::net::TcpListener;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    harden_process_dumpable();
    let guard = Config::from_env()?;
    let mut args = env::args().skip(1);
    let command = args.next();
    if command.as_deref() == Some("--check-config") {
        return Ok(());
    }

    // Migrations use PostgreSQL session locks, so prefer the direct connection
    // when the hosting integration also provides a transaction-pooled URL.
    let router = if let Ok(database_url) =
        env::var("DATABASE_URL").or_else(|_| env::var("DATABASE_URL_UNPOOLED"))
    {
        let migration_url = env::var("MIGRATION_DATABASE_URL")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .or_else(|| {
                env::var("DATABASE_URL_UNPOOLED")
                    .ok()
                    .map(|value| value.trim().to_owned())
                    .filter(|value| !value.is_empty())
            })
            .unwrap_or_else(|| database_url.clone());
        let same_connection = migration_url == database_url;
        let migration_pool = PgPoolOptions::new()
            .max_connections(if same_connection { 16 } else { 1 })
            .connect(&migration_url)
            .await?;
        sqlx::migrate!("../../migrations")
            .run(&migration_pool)
            .await?;
        let pool = if same_connection {
            migration_pool
        } else {
            migration_pool.close().await;
            PgPoolOptions::new()
                .max_connections(16)
                .connect(&database_url)
                .await?
        };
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
        let https_origin = config.allowed_origin.starts_with("https://");
        config.secure_cookies = https_origin;
        if let Ok(secure) = env::var("SESSION_COOKIE_SECURE") {
            let secure = secure.eq_ignore_ascii_case("true");
            if https_origin && !secure {
                return Err(
                    "SESSION_COOKIE_SECURE=false is not allowed with an HTTPS origin".into(),
                );
            }
            config.secure_cookies = secure;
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

#[cfg(target_os = "linux")]
fn harden_process_dumpable() {
    unsafe extern "C" {
        fn prctl(option: i32, ...) -> i32;
    }
    const PR_SET_DUMPABLE: i32 = 4;
    // SAFETY: prctl with PR_SET_DUMPABLE and zero only marks this process
    // non-dumpable, preventing co-located child processes from reading the
    // API's /proc/<pid>/environ (which holds service credentials).
    unsafe {
        let _ = prctl(PR_SET_DUMPABLE, 0usize, 0usize, 0usize, 0usize);
    }
}

#[cfg(not(target_os = "linux"))]
fn harden_process_dumpable() {}
