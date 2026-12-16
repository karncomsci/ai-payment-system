mod health;

use std::{env, error::Error};
use tokio::net::TcpListener;

use infrastructure::config::Config;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    Config::from_env()?;
    if env::args().nth(1).as_deref() == Some("--check-config") {
        return Ok(());
    }

    let address = env::var("API_BIND_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let listener = TcpListener::bind(address).await?;
    axum::serve(listener, health::routes()).await?;
    Ok(())
}
