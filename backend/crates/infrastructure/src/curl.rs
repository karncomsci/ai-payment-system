//! Hardened `curl` subprocess helper for server-side HTTPS integrations.
//!
//! Keeping secrets and request bodies on stdin avoids leaking them in process
//! arguments, while the fixed flags prevent config-file overrides, protocol
//! downgrades, redirects and unbounded response downloads.

use std::{
    io::Write,
    process::{Command, Stdio},
};

const MAX_RESPONSE_BYTES: &str = "262144";

/// Minimal environment variables needed by `curl` on Linux and Windows without
/// exposing application secrets or proxy overrides (`HTTP(S)_PROXY`, `DATABASE_URL`, etc.).
const SAFE_CURL_ENV_KEYS: &[&str] = &[
    "PATH",
    "SystemRoot",
    "SYSTEMROOT",
    "WINDIR",
    "COMSPEC",
    "TEMP",
    "TMP",
    "TMPDIR",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "CURL_CA_BUNDLE",
    "LANG",
    "LC_ALL",
];

#[derive(Debug, thiserror::Error)]
pub enum CurlError {
    #[error("curl is unavailable")]
    Unavailable,
    #[error("curl request timed out")]
    Timeout,
    #[error("curl request failed")]
    Failed,
}

fn build_curl_command() -> Command {
    let mut cmd = Command::new("curl");
    cmd.env_clear();
    for key in SAFE_CURL_ENV_KEYS {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd
}

/// Escape a value embedded inside a `curl --config` quoted string.
pub fn escape_config(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

/// Run a curl config synchronously. Call from `spawn_blocking` or a blocking thread.
pub fn run(config: &str, timeout_seconds: u64) -> Result<Vec<u8>, CurlError> {
    let timeout = timeout_seconds.to_string();
    let mut child = build_curl_command()
        .args([
            "--disable",
            "--config",
            "-",
            "--proto",
            "=https",
            "--silent",
            "--fail",
            "--max-time",
            &timeout,
            "--max-filesize",
            MAX_RESPONSE_BYTES,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| CurlError::Unavailable)?;
    if let Some(mut stdin) = child.stdin.take()
        && stdin.write_all(config.as_bytes()).is_err()
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(CurlError::Failed);
    }
    let output = child.wait_with_output().map_err(|_| CurlError::Failed)?;
    if !output.status.success() {
        if output.status.code() == Some(28) {
            return Err(CurlError::Timeout);
        }
        return Err(CurlError::Failed);
    }
    Ok(output.stdout)
}

/// Run a curl config off the async runtime so a slow external call cannot block Tokio.
pub async fn request(config: String, timeout_seconds: u64) -> Result<Vec<u8>, CurlError> {
    tokio::task::spawn_blocking(move || run(&config, timeout_seconds))
        .await
        .map_err(|_| CurlError::Unavailable)?
}

/// Run a curl config synchronously and return the HTTP status code, discarding the body.
pub fn run_status(config: &str, timeout_seconds: u64) -> Result<u16, CurlError> {
    let timeout = timeout_seconds.to_string();
    let null_device = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let mut child = build_curl_command()
        .args([
            "--disable",
            "--config",
            "-",
            "--proto",
            "=https",
            "--silent",
            "--max-time",
            &timeout,
            "--max-filesize",
            MAX_RESPONSE_BYTES,
            "--output",
            null_device,
            "--write-out",
            "%{http_code}",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| CurlError::Unavailable)?;
    if let Some(mut stdin) = child.stdin.take()
        && stdin.write_all(config.as_bytes()).is_err()
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(CurlError::Failed);
    }
    let output = child.wait_with_output().map_err(|_| CurlError::Failed)?;
    if !output.status.success() {
        if output.status.code() == Some(28) {
            return Err(CurlError::Timeout);
        }
        return Err(CurlError::Failed);
    }
    let status_code = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<u16>()
        .unwrap_or(0);
    Ok(status_code)
}

/// Run a curl config off the async runtime and return the HTTP status code.
pub async fn request_status(config: String, timeout_seconds: u64) -> Result<u16, CurlError> {
    tokio::task::spawn_blocking(move || run_status(&config, timeout_seconds))
        .await
        .map_err(|_| CurlError::Unavailable)?
}
