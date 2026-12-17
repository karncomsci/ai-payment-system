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

#[derive(Debug, thiserror::Error)]
pub enum CurlError {
    #[error("curl is unavailable")]
    Unavailable,
    #[error("curl request failed")]
    Failed,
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
    let mut child = Command::new("curl")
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
