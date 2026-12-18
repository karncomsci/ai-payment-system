//! Session-scoped turn orchestration for the mock checkout flow.

use std::{
    collections::{BTreeMap, HashSet},
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    time::Duration,
};

use crate::mcp::McpHost;
use application::{
    cart::{self, Cart, CartError, CartItem, ProductSummary},
    identity::Principal,
    quote::{self, Quote, QuoteError, QuoteItem, QuoteRequest},
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

const MAX_MESSAGE_BYTES: usize = 4096;
const MAX_PROPOSAL_BYTES: usize = 16384;
const PROPOSAL_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AgentId {
    Claude,
    Codex,
    Gemini,
}

/// Set by the trusted host after checking the subscription and official sign-in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SubscriptionState {
    Ready,
    LoginRequired,
    Unverified,
}

pub struct Agent<'a> {
    pub id: AgentId,
    pub subscription: SubscriptionState,
    pub provider: &'a dyn LlmProvider,
}

#[derive(Clone, Copy, Default)]
pub struct Route<'a> {
    pub agents: &'a [Agent<'a>],
    pub automatic_fallback: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Language {
    Thai,
    English,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CartChange {
    pub variant_id: Uuid,
    pub quantity: i32,
    pub expected_version: i64,
}

/// A write intent established by the authenticated channel, never supplied by the model.
#[derive(Clone, Copy)]
pub enum CustomerIntent<'a> {
    Conversation,
    SetQuantity(CartChange),
    RequestQuote {
        address_id: Uuid,
        shipping_option: &'a str,
        coupon: Option<&'a str>,
        cart_version: i64,
    },
}

pub struct Turn<'a> {
    pub cart_id: Uuid,
    pub quote_id: Option<Uuid>,
    pub language: Language,
    pub message: &'a str,
    pub intent: CustomerIntent<'a>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AllowedIntent {
    Conversation,
    SetQuantity(CartChange),
    RequestQuote,
}

/// The provider receives no session, owner, cart, address or confirmation identifiers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Context<'a> {
    pub language: Language,
    pub channel: &'a str,
    pub message: &'a str,
    pub cart_version: i64,
    pub line_count: usize,
    pub can_confirm: bool,
    pub intent: AllowedIntent,
}

pub struct ModelInput<'a> {
    pub system_prompt: &'a str,
    pub context: Context<'a>,
    pub tool_schemas: &'a [(&'static str, &'a Value)],
}

#[derive(Debug, Eq, PartialEq)]
pub enum ProviderError {
    QuotaExhausted,
    LoginRequired,
    Unavailable,
}

pub type Proposal<'a> = Pin<Box<dyn Future<Output = Result<String, ProviderError>> + Send + 'a>>;

pub trait LlmProvider: Send + Sync {
    fn propose<'a>(&'a self, input: ModelInput<'a>) -> Proposal<'a>;

    fn timeout(&self) -> Duration {
        PROPOSAL_TIMEOUT
    }
}

/// Runs the local Codex CLI with the signed-in ChatGPT subscription account.
/// It never needs an OpenAI API key.
pub struct CodexLlm {
    pub bin: PathBuf,
    pub model: Option<String>,
}

impl LlmProvider for CodexLlm {
    fn propose<'a>(&'a self, input: ModelInput<'a>) -> Proposal<'a> {
        Box::pin(async move {
            let context = serde_json::json!({
                "language": match input.context.language {
                    Language::Thai => "th",
                    Language::English => "en",
                },
                "channel": input.context.channel,
                "message": input.context.message,
                "cart_version": input.context.cart_version,
                "line_count": input.context.line_count,
                "can_confirm": input.context.can_confirm,
            });
            let tools = serde_json::to_string(
                &input
                    .tool_schemas
                    .iter()
                    .map(|(_, schema)| schema)
                    .collect::<Vec<_>>(),
            )
            .map_err(|_| ProviderError::Unavailable)?;
            let prompt = format!(
                "{system}\n\n{context_rule}\n\n<context_json>\n{context}\n</context_json>\n\n<allowed_tool_schemas>\n{tools}\n</allowed_tool_schemas>\n\n<response_rule>\nReturn exactly one JSON object that matches one allowed tool schema. Do not add markdown fences or any text outside the JSON object. Never invent prices, stock, payment status, URLs, or discounts.\n</response_rule>",
                system = input.system_prompt,
                context_rule = "You choose the next storefront tool. The host executes the tool and owns all transaction facts.",
                context = context,
                tools = tools,
            );
            call_codex(self, &prompt).await
        })
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(90)
    }
}

async fn call_codex(provider: &CodexLlm, prompt: &str) -> Result<String, ProviderError> {
    use tokio::{io::AsyncWriteExt, process::Command};

    struct ScratchDir(PathBuf);
    impl Drop for ScratchDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let workdir = std::env::temp_dir().join(format!("saidee-codex-{}", Uuid::new_v4()));
    tokio::fs::create_dir(&workdir)
        .await
        .map_err(|_| ProviderError::Unavailable)?;
    let _cleanup = ScratchDir(workdir.clone());
    let output_path = workdir.join("last-message.json");

    let mut command = Command::new(&provider.bin);
    // The CLI needs its own login and runtime, never the store's credentials.
    command.env_clear();
    for key in [
        "PATH",
        "HOME",
        "USERPROFILE",
        "CODEX_HOME",
        "SystemRoot",
        "LOCALAPPDATA",
        "APPDATA",
        "TEMP",
        "TMP",
        "TMPDIR",
        "LANG",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    // Containers that block bubblewrap user namespaces (for example Vercel) can opt
    // into the container boundary explicitly; local runs keep the read-only sandbox.
    let sandbox = match std::env::var("CODEX_SANDBOX").as_deref() {
        Ok("danger-full-access") => "danger-full-access",
        _ => "read-only",
    };
    command
        .arg("exec")
        .arg("-c")
        .arg("forced_login_method=chatgpt")
        .arg("-c")
        .arg("shell_environment_policy.inherit=none")
        .arg("--ephemeral")
        .arg("--ignore-user-config")
        .arg("--skip-git-repo-check")
        .arg("-c")
        .arg("approval_policy=never")
        .arg("--sandbox")
        .arg(sandbox)
        .arg("--color")
        .arg("never")
        .arg("-C")
        .arg(&workdir)
        .arg("-o")
        .arg(&output_path)
        .arg("-")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    if let Some(model) = provider.model.as_deref()
        && !model.is_empty()
        && model != "default"
    {
        command.arg("-m").arg(model);
    }

    let mut child = command.spawn().map_err(|error| {
        eprintln!("codex spawn failed: {error}");
        ProviderError::Unavailable
    })?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(prompt.as_bytes())
            .await
            .map_err(|_| ProviderError::Unavailable)?;
        drop(stdin);
    }
    let output = child
        .wait_with_output()
        .await
        .map_err(|_| ProviderError::Unavailable)?;
    if !output.status.success() {
        let raw_stderr = String::from_utf8_lossy(&output.stderr);
        let detail: String = raw_stderr
            .lines()
            .rev()
            .take(3)
            .collect::<Vec<_>>()
            .join(" | ")
            .chars()
            .take(400)
            .collect();
        eprintln!(
            "codex exec failed: status={} stderr={detail}",
            output.status
        );
        let stderr = raw_stderr.to_ascii_lowercase();
        if stderr.contains("login") || stderr.contains("unauthorized") || stderr.contains("auth") {
            return Err(ProviderError::LoginRequired);
        }
        return Err(ProviderError::Unavailable);
    }
    let raw = tokio::fs::read_to_string(&output_path)
        .await
        .map_err(|_| ProviderError::Unavailable)?;
    Ok(extract_json_object(raw.trim()).unwrap_or_else(|| raw.trim().to_owned()))
}

fn extract_json_object(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let without_fence = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|inner| inner.strip_suffix("```"))
        .map(str::trim)
        .unwrap_or(trimmed);
    if without_fence.starts_with('{') && without_fence.ends_with('}') {
        return Some(without_fence.to_owned());
    }
    let start = without_fence.find('{')?;
    let end = without_fence.rfind('}')?;
    (end > start).then(|| without_fence[start..=end].to_owned())
}

/// Deterministic local provider. It never contacts an external service.
pub struct MockLlm;

impl LlmProvider for MockLlm {
    fn propose<'a>(&'a self, input: ModelInput<'a>) -> Proposal<'a> {
        Box::pin(async move {
            let proposal = match input.context.intent {
                AllowedIntent::SetQuantity(change) => serde_json::json!({
                    "tool": "update_cart",
                    "variant_id": change.variant_id,
                    "quantity": change.quantity,
                    "expected_version": change.expected_version,
                }),
                AllowedIntent::RequestQuote => serde_json::json!({"tool": "quote_checkout"}),
                AllowedIntent::Conversation => {
                    let query = input.context.message.trim();
                    match query.to_ascii_lowercase().as_str() {
                        "ตะกร้า" | "ดูตะกร้า" | "cart" | "show my cart" =>
                        {
                            serde_json::json!({"tool": "get_cart"})
                        }
                        "ติดต่อพนักงาน" | "ขอคุยกับพนักงาน" | "contact staff" | "talk to a person" =>
                        {
                            serde_json::json!({"tool": "handoff"})
                        }
                        question
                            if [
                                "คืนสินค้า",
                                "เปลี่ยนสินค้า",
                                "รับประกัน",
                                "refund",
                                "return policy",
                                "warranty",
                            ]
                            .iter()
                            .any(|term| question.contains(term)) =>
                        {
                            serde_json::json!({"tool": "handoff"})
                        }
                        _ => serde_json::json!({
                            "tool": "search_products",
                            "query": query.strip_prefix("ค้นหา ")
                                .or_else(|| query.strip_prefix("search ")).unwrap_or(query),
                        }),
                    }
                }
            };
            Ok(proposal.to_string())
        })
    }
}

#[derive(Debug)]
pub struct CartView {
    pub version: i64,
    pub items: Vec<CartItem>,
}

impl From<Cart> for CartView {
    fn from(cart: Cart) -> Self {
        Self {
            version: cart.version,
            items: cart.items,
        }
    }
}

#[derive(Debug)]
pub struct QuoteView {
    pub id: Uuid,
    pub version: i64,
    pub items: Vec<QuoteItem>,
    pub subtotal_minor: i64,
    pub discount_minor: i64,
    pub shipping_minor: i64,
    pub tax_minor: i64,
    pub tax_policy: String,
    pub amount_minor: i64,
    pub currency: String,
    pub methods: Vec<String>,
    pub expires_at: DateTime<Utc>,
}

impl From<Quote> for QuoteView {
    fn from(quote: Quote) -> Self {
        Self {
            id: quote.quote_id,
            version: quote.version,
            items: quote.items,
            subtotal_minor: quote.subtotal_minor,
            discount_minor: quote.discount_minor,
            shipping_minor: quote.shipping_minor,
            tax_minor: quote.tax_minor,
            tax_policy: quote.tax_policy,
            amount_minor: quote.amount_minor,
            currency: quote.currency,
            methods: quote.methods,
            expires_at: quote.expires_at,
        }
    }
}

#[derive(Debug)]
pub enum Reply {
    Ask,
    Products(Vec<ProductSummary>),
    Cart(CartView),
    CartChanged(CartView),
    ConfirmationRequired(QuoteView),
    Handoff,
}

impl Reply {
    /// Customer-visible text is owned by the host. Model output cannot add URLs,
    /// payment status, or claims about the transaction.
    pub fn message(&self, language: Language) -> &'static str {
        let (thai, english) = match self {
            Self::Ask => (
                "คุณกำลังมองหาสินค้าแบบไหน หรือต้องการให้ช่วยตรวจตะกร้าไหมครับ",
                "What are you looking for? I can also review your cart.",
            ),
            Self::Products(items) if items.is_empty() => (
                "ยังไม่พบสินค้าที่ตรงกับคำค้นครับ ลองระบุสีหรือประเภทสินค้าอีกครั้งได้ไหมครับ",
                "I didn’t find a match. Could you try a different color or product type?",
            ),
            Self::Products(_) => ("นี่คือสินค้าที่พบครับ", "Here are the matching products."),
            Self::Cart(_) => ("นี่คือตะกร้าปัจจุบันครับ", "Here’s your current cart."),
            Self::CartChanged(_) => (
                "ตะกร้ามีการเปลี่ยนแปลง กรุณาตรวจรายการล่าสุดก่อนแก้ไขอีกครั้งครับ",
                "Your cart has changed. Please review it before making another change.",
            ),
            Self::ConfirmationRequired(_) => (
                "กรุณาตรวจยอดและเลือกวิธีชำระ จากนั้นกดปุ่มยืนยันครับ",
                "Review the total, choose a payment method, and press Confirm.",
            ),
            Self::Handoff => (
                "ตอนนี้ผู้ช่วยไม่พร้อมให้บริการ กรุณาติดต่อพนักงานเพื่อดำเนินการต่อครับ",
                "The assistant is unavailable. Please contact our staff to continue.",
            ),
        };
        match language {
            Language::Thai => thai,
            Language::English => english,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ChatError {
    #[error("invalid chat configuration")]
    InvalidPolicy,
    #[error("chat message is empty or too large")]
    InvalidMessage,
    #[error(transparent)]
    Cart(#[from] CartError),
    #[error(transparent)]
    Quote(#[from] QuoteError),
    #[error("catalog lookup failed")]
    Catalog(#[from] sqlx::Error),
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "snake_case")]
enum Tool {
    SearchProducts,
    GetCart,
    UpdateCart,
    QuoteCheckout,
    ShowConfirmation,
    Ask,
    Handoff,
}

impl Tool {
    fn name(self) -> &'static str {
        match self {
            Self::SearchProducts => "search_products",
            Self::GetCart => "get_cart",
            Self::UpdateCart => "update_cart",
            Self::QuoteCheckout => "quote_checkout",
            Self::ShowConfirmation => "show_confirmation",
            Self::Ask => "ask",
            Self::Handoff => "handoff",
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "tool", rename_all = "snake_case", deny_unknown_fields)]
enum Decision {
    SearchProducts {
        query: String,
    },
    GetCart {},
    UpdateCart {
        variant_id: Uuid,
        quantity: i32,
        expected_version: i64,
    },
    QuoteCheckout {},
    ShowConfirmation {},
    Ask {},
    Handoff {},
}

impl Decision {
    fn tool(&self) -> Tool {
        match self {
            Self::SearchProducts { .. } => Tool::SearchProducts,
            Self::GetCart { .. } => Tool::GetCart,
            Self::UpdateCart { .. } => Tool::UpdateCart,
            Self::QuoteCheckout { .. } => Tool::QuoteCheckout,
            Self::ShowConfirmation { .. } => Tool::ShowConfirmation,
            Self::Ask { .. } => Tool::Ask,
            Self::Handoff { .. } => Tool::Handoff,
        }
    }
}

pub struct Chat<'a> {
    pool: PgPool,
    system_prompt: &'a str,
    tools: BTreeMap<Tool, Value>,
    quote_ttl_minutes: i32,
    pub mcp_server_bin: Option<PathBuf>,
    pub catalog_database_url: Option<String>,
}

impl<'a> Chat<'a> {
    /// The host loads the versioned prompt and tool-policy files from its deployment.
    pub fn new(
        pool: PgPool,
        system_prompt: &'a str,
        tool_policies: &str,
        quote_ttl_minutes: i32,
    ) -> Result<Self, ChatError> {
        let tools: BTreeMap<Tool, Value> =
            serde_json::from_str(tool_policies).map_err(|_| ChatError::InvalidPolicy)?;
        if system_prompt.trim().is_empty()
            || quote_ttl_minutes <= 0
            || tools.is_empty()
            || tools.iter().any(|(tool, schema)| {
                schema["properties"]["tool"]["const"].as_str() != Some(tool.name())
                    || schema["additionalProperties"].as_bool() != Some(false)
            })
        {
            return Err(ChatError::InvalidPolicy);
        }
        Ok(Self {
            pool,
            system_prompt,
            tools,
            quote_ttl_minutes,
            mcp_server_bin: None,
            catalog_database_url: None,
        })
    }

    pub fn enable_mcp(&mut self, bin: PathBuf, database_url: String) {
        self.mcp_server_bin = Some(bin);
        self.catalog_database_url = Some(database_url);
    }

    pub async fn run_turn(
        &self,
        principal: &Principal<'_>,
        turn: Turn<'_>,
        route: Route<'_>,
    ) -> Result<Reply, ChatError> {
        let message = turn.message.trim();
        if message.is_empty() || message.len() > MAX_MESSAGE_BYTES {
            return Err(ChatError::InvalidMessage);
        }
        let cart = cart::get_cart(&self.pool, principal, turn.cart_id).await?;
        if matches!(turn.intent, CustomerIntent::Conversation)
            && matches!(
                message
                    .to_ascii_lowercase()
                    .trim_end_matches(['.', '!', '。']),
                "ยืนยัน" | "ยืนยันการสั่งซื้อ" | "confirm" | "confirm checkout"
            )
        {
            return self.confirmation_reply(principal, &turn).await;
        }

        let allowed_intent = match turn.intent {
            CustomerIntent::Conversation => AllowedIntent::Conversation,
            CustomerIntent::SetQuantity(change)
                if change.expected_version == cart.version && change.quantity >= 0 =>
            {
                AllowedIntent::SetQuantity(change)
            }
            CustomerIntent::SetQuantity(_) => return Ok(Reply::CartChanged(cart.into())),
            CustomerIntent::RequestQuote { cart_version, .. } if cart_version == cart.version => {
                AllowedIntent::RequestQuote
            }
            CustomerIntent::RequestQuote { .. } => return Ok(Reply::CartChanged(cart.into())),
        };
        let can_confirm = self.current_quote(principal, &turn).await?.is_some();
        let context = Context {
            language: turn.language,
            channel: &cart.channel,
            message,
            cart_version: cart.version,
            line_count: cart.items.len(),
            can_confirm,
            intent: allowed_intent,
        };
        let schemas: Vec<_> = self
            .tools
            .iter()
            .filter(|(tool, _)| match tool {
                Tool::UpdateCart => matches!(allowed_intent, AllowedIntent::SetQuantity(_)),
                Tool::QuoteCheckout => allowed_intent == AllowedIntent::RequestQuote,
                Tool::ShowConfirmation => can_confirm,
                _ => true,
            })
            .map(|(tool, schema)| (tool.name(), schema))
            .collect();

        let mut tried = HashSet::new();
        let attempts = if route.automatic_fallback {
            route.agents.len()
        } else {
            1
        };
        for agent in route.agents.iter().take(attempts) {
            if agent.subscription != SubscriptionState::Ready || !tried.insert(agent.id) {
                continue;
            }
            let input = ModelInput {
                system_prompt: self.system_prompt,
                context,
                tool_schemas: &schemas,
            };
            let proposal =
                match tokio::time::timeout(agent.provider.timeout(), agent.provider.propose(input))
                    .await
                {
                    Ok(Ok(proposal)) => proposal,
                    Ok(Err(error)) => {
                        eprintln!("assistant provider failed: {error:?}");
                        continue;
                    }
                    Err(_) => {
                        eprintln!("assistant provider timed out");
                        continue;
                    }
                };
            if proposal.len() <= MAX_PROPOSAL_BYTES
                && let Ok(decision) = serde_json::from_str::<Decision>(&proposal)
                && schemas
                    .iter()
                    .any(|(name, _)| *name == decision.tool().name())
            {
                // Only the selected proposal can reach database tools. Failures here
                // are returned to the host without rerunning the model or replaying writes.
                return self.execute(principal, &turn, decision).await;
            }
            return self.confirmation_reply(principal, &turn).await;
        }
        Ok(Reply::Handoff)
    }

    async fn current_quote(
        &self,
        principal: &Principal<'_>,
        turn: &Turn<'_>,
    ) -> Result<Option<Quote>, ChatError> {
        let Some(id) = turn.quote_id else {
            return Ok(None);
        };
        match quote::get_quote(&self.pool, principal, id).await {
            Ok(quote) if quote.cart_id == turn.cart_id => Ok(Some(quote)),
            Ok(_) | Err(QuoteError::NotFound | QuoteError::Expired | QuoteError::Invalidated) => {
                Ok(None)
            }
            Err(error) => Err(error.into()),
        }
    }

    async fn confirmation_reply(
        &self,
        principal: &Principal<'_>,
        turn: &Turn<'_>,
    ) -> Result<Reply, ChatError> {
        Ok(match self.current_quote(principal, turn).await? {
            Some(quote) => Reply::ConfirmationRequired(quote.into()),
            None => Reply::Ask,
        })
    }

    async fn execute(
        &self,
        principal: &Principal<'_>,
        turn: &Turn<'_>,
        decision: Decision,
    ) -> Result<Reply, ChatError> {
        match (decision, turn.intent) {
            (Decision::SearchProducts { query }, _) => {
                let query = query.trim();
                if query.is_empty() || query.chars().count() > 120 {
                    return Ok(Reply::Ask);
                }
                let mut products = if let (Some(bin), Some(url)) =
                    (&self.mcp_server_bin, &self.catalog_database_url)
                {
                    search_products_via_mcp(bin, url, query)
                        .await
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                if products.is_empty() {
                    products = cart::search_products(&self.pool, query).await?;
                }
                products.truncate(3);
                Ok(Reply::Products(products))
            }
            (Decision::GetCart {}, _) => {
                let cart = cart::get_cart(&self.pool, principal, turn.cart_id).await?;
                Ok(Reply::Cart(cart.into()))
            }
            (
                Decision::UpdateCart {
                    variant_id,
                    quantity,
                    expected_version,
                },
                CustomerIntent::SetQuantity(change),
            ) if change
                == (CartChange {
                    variant_id,
                    quantity,
                    expected_version,
                }) =>
            {
                match cart::update_cart_item(
                    &self.pool,
                    principal,
                    turn.cart_id,
                    change.variant_id,
                    change.quantity,
                    change.expected_version,
                )
                .await
                {
                    Ok(_) => Ok(Reply::Cart(
                        cart::get_cart(&self.pool, principal, turn.cart_id)
                            .await?
                            .into(),
                    )),
                    Err(CartError::VersionConflict | CartError::Closed) => Ok(Reply::CartChanged(
                        cart::get_cart(&self.pool, principal, turn.cart_id)
                            .await?
                            .into(),
                    )),
                    Err(error) => Err(error.into()),
                }
            }
            (
                Decision::QuoteCheckout {},
                CustomerIntent::RequestQuote {
                    address_id,
                    shipping_option,
                    coupon,
                    cart_version,
                },
            ) => {
                let quote = quote::create_quote(
                    &self.pool,
                    principal,
                    QuoteRequest {
                        cart_id: turn.cart_id,
                        cart_version,
                        address_id,
                        shipping_option,
                        coupon,
                    },
                    self.quote_ttl_minutes,
                )
                .await?;
                Ok(Reply::ConfirmationRequired(quote.into()))
            }
            (Decision::ShowConfirmation {}, _) => self.confirmation_reply(principal, turn).await,
            (Decision::Handoff {}, _) => Ok(Reply::Handoff),
            _ => Ok(Reply::Ask),
        }
    }
}

async fn search_products_via_mcp(
    bin: &Path,
    database_url: &str,
    query: &str,
) -> Result<Vec<ProductSummary>, ()> {
    let host = McpHost::catalog(bin, database_url).await.map_err(|_| ())?;
    let arguments = serde_json::json!({ "query": query })
        .as_object()
        .cloned()
        .unwrap_or_default();
    let result = host
        .call_tool("search_products", arguments)
        .await
        .map_err(|_| ())?;
    let _ = host.close().await;
    let content = result.structured_content.ok_or(())?;
    let products = content
        .get("products")
        .and_then(|value| value.as_array())
        .ok_or(())?;
    let mut summaries = Vec::with_capacity(products.len());
    for item in products {
        let variant_id = item
            .get("variant_id")
            .and_then(|value| value.as_str())
            .and_then(|value| Uuid::parse_str(value).ok())
            .ok_or(())?;
        let product_id = item
            .get("product_id")
            .and_then(|value| value.as_str())
            .and_then(|value| Uuid::parse_str(value).ok())
            .unwrap_or_default();
        let sku = item
            .get("sku")
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_owned();
        let name_th = item
            .get("name_th")
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_owned();
        let name_en = item
            .get("name_en")
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_owned();
        let size = item
            .get("size")
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_owned();
        let color_th = item
            .get("color_th")
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_owned();
        let color_en = item
            .get("color_en")
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_owned();
        let unit_price_minor = item
            .get("unit_price_minor")
            .and_then(|value| value.as_i64())
            .unwrap_or_default();
        let available = item
            .get("available")
            .and_then(|value| value.as_i64())
            .unwrap_or_default() as i32;
        summaries.push(ProductSummary {
            variant_id,
            product_id,
            sku,
            name_th,
            name_en,
            size,
            color_th,
            color_en,
            unit_price_minor,
            available,
        });
    }
    Ok(summaries)
}
