//! LINE Messaging API delivery adapter (reply once, push with `X-Line-Retry-Key`, T044 / T048).
//!
//! Delivery clients have NO authority to create payments, mutate payment state, or reserve stock.

use std::{
    future::Future,
    io::Write,
    process::{Command, Stdio},
    sync::{Arc, Mutex},
};

use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LineOutboundMessage {
    pub text: String,
    pub payment_url: Option<String>,
    pub postback_action_ref: Option<Uuid>,
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum LineClientError {
    #[error("LINE reply token expired or already used")]
    ReplyTokenExpired,
    #[error("LINE delivery request timed out")]
    Timeout,
    #[error("LINE push not permitted for this user or quota exhausted")]
    PushNotAllowed,
    #[error("LINE transient delivery failure: {0}")]
    Transient(String),
}

pub trait LineMessagingClient {
    /// Reply using a one-time `replyToken` (never reused across retries).
    fn reply(
        &self,
        reply_token: &str,
        message: &LineOutboundMessage,
    ) -> impl Future<Output = Result<(), LineClientError>> + Send;

    /// Push to a verified 1:1 `user_id` carrying a stable `X-Line-Retry-Key` for the same logical push.
    fn push(
        &self,
        user_id: &str,
        retry_key: Uuid,
        message: &LineOutboundMessage,
    ) -> impl Future<Output = Result<(), LineClientError>> + Send;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SentLineMessage {
    pub kind: &'static str,
    pub target: String,
    pub retry_key: Option<Uuid>,
    pub message: LineOutboundMessage,
}

/// Deterministic in-memory mock LINE Messaging API client for local/CI fixtures.
#[derive(Clone, Default)]
pub struct MockLineClient {
    sent: Arc<Mutex<Vec<SentLineMessage>>>,
}

impl MockLineClient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sent_messages(&self) -> Vec<SentLineMessage> {
        self.sent.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

impl LineMessagingClient for MockLineClient {
    async fn reply(
        &self,
        reply_token: &str,
        message: &LineOutboundMessage,
    ) -> Result<(), LineClientError> {
        self.sent
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(SentLineMessage {
                kind: "reply",
                target: reply_token.to_owned(),
                retry_key: None,
                message: message.clone(),
            });
        Ok(())
    }

    async fn push(
        &self,
        user_id: &str,
        retry_key: Uuid,
        message: &LineOutboundMessage,
    ) -> Result<(), LineClientError> {
        self.sent
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(SentLineMessage {
                kind: "push",
                target: user_id.to_owned(),
                retry_key: Some(retry_key),
                message: message.clone(),
            });
        Ok(())
    }
}

/// Real LINE Messaging API HTTPS client (`LINE_MODE=real`) using `curl --config -` over stdin
/// so bearer tokens never appear on the OS process command line.
#[derive(Clone)]
pub struct HttpLineClient {
    channel_access_token: String,
    api_base: String,
}

impl HttpLineClient {
    pub fn new(channel_access_token: impl Into<String>) -> Self {
        Self {
            channel_access_token: channel_access_token.into(),
            api_base: "https://api.line.me".into(),
        }
    }

    fn build_messages_json(message: &LineOutboundMessage) -> Value {
        let mut quick_items = Vec::new();
        if let Some(action_ref) = message.postback_action_ref {
            quick_items.push(json!({
                "type": "action",
                "action": {
                    "type": "postback",
                    "label": "ยืนยันสั่งซื้อ (Link)",
                    "data": format!("action_ref={action_ref}"),
                    "displayText": "ยืนยันสั่งซื้อผ่าน Payment Link"
                }
            }));
        }
        if let Some(ref url) = message.payment_url {
            quick_items.push(json!({
                "type": "action",
                "action": {
                    "type": "uri",
                    "label": "เปิดหน้าชำระเงิน TEST",
                    "uri": url
                }
            }));
        }

        let text_body = match message.payment_url {
            Some(ref url) if !message.text.contains(url) => format!("{}\n{}", message.text, url),
            _ => message.text.clone(),
        };

        let mut msg = json!({
            "type": "text",
            "text": text_body,
        });
        if !quick_items.is_empty() {
            msg["quickReply"] = json!({ "items": quick_items });
        }
        json!([msg])
    }

    fn send_https_json(
        &self,
        endpoint: &str,
        retry_key: Option<Uuid>,
        payload: &Value,
        is_reply: bool,
    ) -> Result<(), LineClientError> {
        let url = format!("{}{}", self.api_base.trim_end_matches('/'), endpoint);
        let body = payload.to_string();
        let mut config_stdin = String::new();
        config_stdin.push_str(&format!("url = \"{}\"\n", escape_curl_cfg(&url)));
        config_stdin.push_str("request = \"POST\"\n");
        config_stdin.push_str("header = \"Content-Type: application/json\"\n");
        config_stdin.push_str(&format!(
            "header = \"Authorization: Bearer {}\"\n",
            escape_curl_cfg(&self.channel_access_token)
        ));
        if let Some(key) = retry_key {
            config_stdin.push_str(&format!("header = \"X-Line-Retry-Key: {key}\"\n"));
        }
        config_stdin.push_str(&format!("data-raw = \"{}\"\n", escape_curl_cfg(&body)));

        let mut child = Command::new("curl")
            .args([
                "--silent",
                "--show-error",
                "--max-time",
                "10",
                "--output",
                "/dev/null",
                "--write-out",
                "%{http_code}",
                "--config",
                "-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| LineClientError::Transient(format!("failed to spawn curl: {e}")))?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(config_stdin.as_bytes())
                .map_err(|e| LineClientError::Transient(format!("curl stdin error: {e}")))?;
        }

        let output = child
            .wait_with_output()
            .map_err(|e| LineClientError::Transient(format!("curl wait error: {e}")))?;

        if !output.status.success() {
            if output.status.code() == Some(28) {
                return Err(LineClientError::Timeout);
            }
            return Err(LineClientError::Transient("curl HTTPS call failed".into()));
        }

        let status_code: u16 = String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse()
            .unwrap_or(0);

        match status_code {
            200..=299 => Ok(()),
            400 if is_reply => Err(LineClientError::ReplyTokenExpired),
            401 | 403 | 429 => Err(LineClientError::PushNotAllowed),
            408 | 504 => Err(LineClientError::Timeout),
            other => Err(LineClientError::Transient(format!("LINE API HTTP {other}"))),
        }
    }
}

fn escape_curl_cfg(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

impl LineMessagingClient for HttpLineClient {
    async fn reply(
        &self,
        reply_token: &str,
        message: &LineOutboundMessage,
    ) -> Result<(), LineClientError> {
        let payload = json!({
            "replyToken": reply_token,
            "messages": Self::build_messages_json(message),
        });
        self.send_https_json("/v2/bot/message/reply", None, &payload, true)
    }

    async fn push(
        &self,
        user_id: &str,
        retry_key: Uuid,
        message: &LineOutboundMessage,
    ) -> Result<(), LineClientError> {
        let payload = json!({
            "to": user_id,
            "messages": Self::build_messages_json(message),
        });
        self.send_https_json("/v2/bot/message/push", Some(retry_key), &payload, false)
    }
}

/// Runtime enum allowing the worker to use `MockLineClient` in `LINE_MODE=fixtures`
/// and `HttpLineClient` in `LINE_MODE=real`.
#[derive(Clone)]
pub enum AnyLineClient {
    Mock(MockLineClient),
    Http(HttpLineClient),
}

impl LineMessagingClient for AnyLineClient {
    async fn reply(
        &self,
        reply_token: &str,
        message: &LineOutboundMessage,
    ) -> Result<(), LineClientError> {
        match self {
            Self::Mock(c) => c.reply(reply_token, message).await,
            Self::Http(c) => c.reply(reply_token, message).await,
        }
    }

    async fn push(
        &self,
        user_id: &str,
        retry_key: Uuid,
        message: &LineOutboundMessage,
    ) -> Result<(), LineClientError> {
        match self {
            Self::Mock(c) => c.push(user_id, retry_key, message).await,
            Self::Http(c) => c.push(user_id, retry_key, message).await,
        }
    }
}
