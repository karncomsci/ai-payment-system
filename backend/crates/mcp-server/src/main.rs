use std::{env, process::ExitCode};

use application::{
    cart::search_products,
    payment_creation::{PaymentJobClaim, authorize_creation},
};
use domain::payment::PaymentMethod;
use infrastructure::{
    config::Config,
    mock_payment::{CreateMockPayment, MockArtifact, MockPaymentProvider, MockPaymentStatus},
};
use rmcp::{
    ErrorData, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResult, Implementation, JsonObject, ListToolsResult,
        PaginatedRequestParams, ServerCapabilities, ServerInfo, Tool,
    },
    service::{RequestContext, RoleServer},
    transport::stdio,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use uuid::Uuid;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    if let Err(error) = Config::from_env() {
        eprintln!("{error}");
        return ExitCode::FAILURE;
    }

    let args: Vec<_> = env::args().skip(1).collect();
    let tools = match args.as_slice() {
        [arg] if arg == "--check-config" => return ExitCode::SUCCESS,
        [arg] if arg == "--payment-worker" => load_worker(),
        [] => pool_from_env("MCP_CATALOG_DATABASE_URL").map(ShopTools::Catalog),
        _ => Err("Unknown MCP startup option"),
    };

    match tools {
        Ok(tools) => {
            if let Ok(service) = tools.serve(stdio()).await
                && service.waiting().await.is_ok()
            {
                return ExitCode::SUCCESS;
            }
            eprintln!("MCP stdio session failed");
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn pool_from_env(setting: &'static str) -> Result<PgPool, &'static str> {
    let url = env::var(setting).map_err(|_| setting)?;
    PgPoolOptions::new()
        .max_connections(4)
        .connect_lazy(&url)
        .map_err(|_| setting)
}

fn load_worker() -> Result<ShopTools, &'static str> {
    let pool = pool_from_env("MCP_WORKER_DATABASE_URL")?;
    let origin =
        env::var("MCP_MOCK_CHECKOUT_ORIGIN").map_err(|_| "Missing mock checkout origin")?;
    let provider = MockPaymentProvider::new(pool.clone(), &origin)
        .map_err(|_| "Invalid mock checkout origin")?;
    let job_id = env::var("MCP_PAYMENT_JOB_ID")
        .ok()
        .and_then(|id| id.parse().ok())
        .ok_or("Missing or invalid payment job ID")?;
    let attempts = env::var("MCP_PAYMENT_JOB_ATTEMPTS")
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|n| *n > 0)
        .ok_or("Missing or invalid payment job claim")?;
    Ok(ShopTools::PaymentWorker {
        pool,
        provider,
        claim: PaymentJobClaim { job_id, attempts },
    })
}

// The trusted parent chooses this role once at startup. No protocol input can change it.
enum ShopTools {
    Catalog(PgPool),
    PaymentWorker {
        pool: PgPool,
        provider: MockPaymentProvider,
        claim: PaymentJobClaim,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    query: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    order_id: Uuid,
    confirmation_ref: Uuid,
}

impl ServerHandler for ShopTools {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build()).with_server_info(
            Implementation::new("commerce-mock", env!("CARGO_PKG_VERSION")),
        )
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let tools = match self {
            Self::Catalog(_) => vec![make_tool(
                "search_products",
                "Search the public catalog",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["query"],
                    "properties": {"query": {"type": "string", "minLength": 1, "maxLength": 120}},
                }),
                catalog_output_schema(),
            )],
            Self::PaymentWorker { .. } => [
                (
                    "create_payment_link",
                    "Create a TEST checkout link for a committed LINK consent",
                    PaymentMethod::Link,
                    "checkout_url",
                ),
                (
                    "create_promptpay_qr",
                    "Create a TEST QR reference for a committed PROMPTPAY_QR consent",
                    PaymentMethod::PromptpayQr,
                    "qr_ref",
                ),
            ]
            .into_iter()
            .map(|(name, description, method, artifact)| {
                make_tool(
                    name,
                    description,
                    json!({
                        "type": "object",
                        "additionalProperties": false,
                        "required": ["order_id", "confirmation_ref"],
                        "properties": {
                            "order_id": {"type": "string", "format": "uuid"},
                            "confirmation_ref": {"type": "string", "format": "uuid"},
                        },
                    }),
                    payment_output_schema(method, artifact),
                )
            })
            .collect(),
        };
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        match (self, request.name.as_ref()) {
            (Self::Catalog(pool), "search_products") => {
                let args: Search = parse(request.arguments)?;
                let query = args.query.trim();
                if !(1..=120).contains(&query.chars().count()) {
                    return Err(ErrorData::invalid_params("Invalid catalog query", None));
                }
                let items = search_products(pool, query)
                    .await
                    .map_err(|_| unavailable())?;
                Ok(CallToolResult::structured(json!({
                    "products": items.into_iter().take(3).map(|item| json!({
                        "variant_id": item.variant_id,
                        "product_id": item.product_id,
                        "sku": item.sku,
                        "name_th": item.name_th,
                        "name_en": item.name_en,
                        "size": item.size,
                        "color_th": item.color_th,
                        "color_en": item.color_en,
                        "unit_price_minor": item.unit_price_minor,
                        "available": item.available,
                    })).collect::<Vec<_>>()
                })))
            }
            (
                Self::PaymentWorker {
                    pool,
                    provider,
                    claim,
                },
                name,
            ) => {
                let method = match name {
                    "create_payment_link" => PaymentMethod::Link,
                    "create_promptpay_qr" => PaymentMethod::PromptpayQr,
                    _ => return Err(tool_unavailable()),
                };
                create_payment(pool, provider, *claim, method, parse(request.arguments)?).await
            }
            _ => Err(tool_unavailable()),
        }
    }
}

fn make_tool(name: &'static str, description: &'static str, input: Value, output: Value) -> Tool {
    Tool::new(
        name,
        description,
        input.as_object().expect("object input schema").clone(),
    )
    .with_raw_output_schema(
        output
            .as_object()
            .expect("object output schema")
            .clone()
            .into(),
    )
}

fn catalog_output_schema() -> Value {
    json!({
        "type": "object", "additionalProperties": false, "required": ["products"],
        "properties": {"products": {"type": "array", "maxItems": 3, "items": {
            "type": "object", "additionalProperties": false,
            "required": ["variant_id", "product_id", "sku", "name_th", "name_en", "size", "color_th", "color_en", "unit_price_minor", "available"],
            "properties": {
                "variant_id": {"type": "string", "format": "uuid"},
                "product_id": {"type": "string", "format": "uuid"},
                "sku": {"type": "string"},
                "name_th": {"type": "string"}, "name_en": {"type": "string"}, "size": {"type": "string"},
                "color_th": {"type": "string"}, "color_en": {"type": "string"},
                "unit_price_minor": {"type": "integer", "minimum": 0},
                "available": {"type": "integer", "minimum": 0},
            },
        }}},
    })
}

fn payment_output_schema(method: PaymentMethod, artifact: &str) -> Value {
    json!({
        "type": "object", "additionalProperties": false,
        "required": ["payment_attempt_id", "provider_ref", "merchant_ref", "order_id", "amount_minor",
                     "currency", "method", "status", "mode", "expires_at"],
        "properties": {
            "payment_attempt_id": {"type": "string", "format": "uuid"},
            "provider_ref": {"type": "string", "format": "uuid"},
            "merchant_ref": {"type": "string"}, "order_id": {"type": "string", "format": "uuid"},
            "amount_minor": {"type": "integer", "minimum": 0}, "currency": {"const": "THB"},
            "method": {"const": method.as_str()}, "mode": {"const": "mock"},
            "status": {"enum": ["PENDING", "SUCCEEDED", "FAILED", "EXPIRED", "CANCELLED"]},
            "expires_at": {"type": "string", "format": "date-time"},
            (artifact): {"type": "string", "minLength": 1},
        },
        "if": {"properties": {"status": {"const": "PENDING"}}},
        "then": {"required": [artifact]},
        "else": {"not": {"required": [artifact]}},
    })
}

fn parse<T: for<'de> Deserialize<'de>>(args: Option<JsonObject>) -> Result<T, ErrorData> {
    serde_json::from_value(Value::Object(args.unwrap_or_default()))
        .map_err(|_| ErrorData::invalid_params("Invalid tool arguments", None))
}

fn tool_unavailable() -> ErrorData {
    ErrorData::invalid_params("Tool unavailable for this MCP session", None)
}

fn unavailable() -> ErrorData {
    ErrorData::internal_error("Mock service unavailable", None)
}

async fn create_payment(
    pool: &PgPool,
    provider: &MockPaymentProvider,
    claim: PaymentJobClaim,
    method: PaymentMethod,
    args: Create,
) -> Result<CallToolResult, ErrorData> {
    let binding = authorize_creation(pool, claim, args.order_id, args.confirmation_ref, method)
        .await
        .map_err(|_| unavailable())?
        .ok_or_else(|| ErrorData::invalid_params("No matching committed payment job", None))?;
    let request = CreateMockPayment {
        order_id: binding.order_id,
        merchant_ref: &binding.merchant_ref,
        idempotency_key: binding.idempotency_key,
        amount_minor: binding.amount_minor,
        currency: &binding.currency,
        method,
        expires_at: binding.expires_at,
    };
    let payment = provider
        .create(&request, binding.checked_at)
        .await
        .map_err(|_| unavailable())?;
    if payment.order_id != binding.order_id
        || payment.merchant_ref != binding.merchant_ref
        || payment.amount_minor != binding.amount_minor
        || payment.currency != binding.currency
        || payment.method != method
        || payment.expires_at != binding.expires_at
    {
        return Err(unavailable());
    }

    let status = match payment.status {
        MockPaymentStatus::Pending => "PENDING",
        MockPaymentStatus::Succeeded => "SUCCEEDED",
        MockPaymentStatus::Failed => "FAILED",
        MockPaymentStatus::Expired => "EXPIRED",
        MockPaymentStatus::Cancelled => "CANCELLED",
    };
    let mut result = json!({
        "payment_attempt_id": binding.attempt_id,
        "provider_ref": payment.provider_ref,
        "merchant_ref": payment.merchant_ref,
        "order_id": payment.order_id,
        "amount_minor": payment.amount_minor,
        "currency": payment.currency,
        "method": method,
        "status": status,
        "mode": "mock",
        "expires_at": payment.expires_at,
    });

    match (method, payment.status, payment.artifact) {
        (
            PaymentMethod::Link,
            MockPaymentStatus::Pending,
            Some(MockArtifact::Link { checkout_url }),
        ) if provider.owns_checkout_url(&checkout_url, payment.order_id, payment.provider_ref) => {
            result["checkout_url"] = json!(checkout_url);
        }
        (
            PaymentMethod::PromptpayQr,
            MockPaymentStatus::Pending,
            Some(MockArtifact::PromptpayQr { qr_ref }),
        ) => {
            result["qr_ref"] = json!(qr_ref);
        }
        (_, status, None) if status != MockPaymentStatus::Pending => {}
        _ => return Err(unavailable()),
    }
    Ok(CallToolResult::structured(result))
}
