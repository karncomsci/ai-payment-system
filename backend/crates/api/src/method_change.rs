//! Website method-change HTTP routes matching `contracts/openapi.yaml` (T035).

use axum::{
    Router,
    extract::{Path, State},
    response::Response,
    routing::{get, post},
};
use bytes::Bytes;
use chrono::{DateTime, Utc};
use domain::payment::PaymentMethod;
use http::{HeaderMap, StatusCode};
use infrastructure::mock_payment::{MockPayment, MockPaymentProvider, MockPaymentStatus};
use infrastructure::stripe::Stripe;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use application::method_change::{
    CancellationError, CancellationGateway, ChangeError, ChangeView, ProviderPayment,
    ProviderPaymentStatus, change_status, confirm_change, request_change,
};

use crate::{
    events::append_session_event,
    session::{
        ApiError, AppState, authenticate_web_mutation, authenticate_web_session, json_response,
    },
    web::{load_current_payment_json, load_owned_order_json, parse_json, parse_uuid},
};

pub fn routes(state: AppState) -> Router {
    Router::new()
        .route(
            "/api/v1/orders/{order_id}/method-change",
            get(read_change_status).post(request_method_change),
        )
        .route(
            "/api/v1/orders/{order_id}/method-change/confirm",
            post(confirm_method_change),
        )
        .with_state(state)
}

struct StoreCancellationGateway {
    state: AppState,
    provider: MockPaymentProvider,
}

impl StoreCancellationGateway {
    fn new(state: &AppState) -> Result<Self, ApiError> {
        let provider = MockPaymentProvider::new(state.pool.clone(), &state.config.checkout_origin)
            .map_err(|_| ApiError::internal())?;
        Ok(Self {
            state: state.clone(),
            provider,
        })
    }
}

impl CancellationGateway for StoreCancellationGateway {
    async fn cancel_pending(
        &self,
        merchant_ref: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<ProviderPayment>, CancellationError> {
        let stripe_attempt: Option<(Uuid, Option<String>)> = sqlx::query_as(
            "SELECT i.order_id, p.provider_ref FROM payment_intents i
             JOIN payment_attempts p ON p.intent_id = i.id AND p.order_id = i.order_id
             WHERE i.merchant_ref = $1 AND i.mode = 'stripe_test' AND p.provider = 'stripe'",
        )
        .bind(merchant_ref)
        .fetch_optional(&self.state.pool)
        .await
        .map_err(|_| CancellationError)?;
        if let Some((order_id, provider_ref)) = stripe_attempt {
            let provider_ref = provider_ref.ok_or(CancellationError)?;
            let stripe =
                Stripe::test(&self.state.config.allowed_origin).ok_or(CancellationError)?;
            let mut session = stripe
                .get(&provider_ref)
                .await
                .map_err(|_| CancellationError)?;
            if session.id != provider_ref || !session.owned_by(merchant_ref) {
                return Err(CancellationError);
            }
            if session.status == "open" && session.payment_status == "unpaid" {
                // A timed-out expire may have succeeded. Retrieve authoritative state again.
                let _ = stripe.expire(&provider_ref).await;
                session = stripe
                    .get(&provider_ref)
                    .await
                    .map_err(|_| CancellationError)?;
            }
            if session.id != provider_ref || !session.owned_by(merchant_ref) {
                return Err(CancellationError);
            }
            let amount_minor = session.amount_total.ok_or(CancellationError)?;
            let currency = session
                .currency
                .as_deref()
                .ok_or(CancellationError)?
                .to_ascii_uppercase();
            let (status, paid_at) = if session.expired_unpayable() {
                (ProviderPaymentStatus::Cancelled, None)
            } else if session
                .verified_paid_intent(amount_minor, &currency)
                .is_some()
            {
                (ProviderPaymentStatus::Succeeded, Some(Utc::now()))
            } else {
                return Err(CancellationError);
            };
            return Ok(Some(ProviderPayment {
                provider_ref,
                merchant_ref: merchant_ref.to_owned(),
                order_id,
                amount_minor,
                currency,
                status,
                paid_at,
            }));
        }
        let found = self
            .provider
            .cancel_pending(merchant_ref, now)
            .await
            .map_err(|_| CancellationError)?;
        Ok(found.map(provider_payment))
    }
}

fn provider_payment(payment: MockPayment) -> ProviderPayment {
    let status = match payment.status {
        MockPaymentStatus::Pending => ProviderPaymentStatus::Pending,
        MockPaymentStatus::Succeeded => ProviderPaymentStatus::Succeeded,
        MockPaymentStatus::Failed => ProviderPaymentStatus::Failed,
        MockPaymentStatus::Expired => ProviderPaymentStatus::Expired,
        MockPaymentStatus::Cancelled => ProviderPaymentStatus::Cancelled,
    };
    ProviderPayment {
        provider_ref: payment.provider_ref.to_string(),
        merchant_ref: payment.merchant_ref,
        order_id: payment.order_id,
        amount_minor: payment.amount_minor,
        currency: payment.currency.to_owned(),
        status,
        paid_at: payment.paid_at,
    }
}

fn change_json(view: ChangeView) -> Value {
    match view {
        ChangeView::Cancelling => json!({ "state": "CANCELLING" }),
        ChangeView::Blocked => json!({ "state": "BLOCKED" }),
        ChangeView::AwaitingConfirmation {
            method,
            action_ref,
            expires_at,
        } => json!({
            "state": "AWAITING_CONFIRMATION",
            "action": {
                "method": method.as_str(),
                "action_ref": action_ref.to_string(),
            },
            "expires_at": expires_at.to_rfc3339(),
        }),
    }
}

fn map_change_error(error: ChangeError) -> ApiError {
    match error {
        ChangeError::NotFound => ApiError::not_found("Order not found"),
        ChangeError::InvalidAction => {
            ApiError::forbidden("Confirmation action is invalid or does not match")
        }
        ChangeError::BadRequest(message) => ApiError::bad_request(message),
        ChangeError::Conflict(message) => {
            ApiError::new(StatusCode::CONFLICT, "CHANGE_CONFLICT", message, false)
        }
        ChangeError::Expired => ApiError::new(
            StatusCode::GONE,
            "CHANGE_EXPIRED",
            "Confirmation action has expired",
            false,
        ),
        ChangeError::Settlement(_) | ChangeError::Database(_) => ApiError::internal(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestChangeBody {
    payment_attempt_id: String,
    method: PaymentMethod,
}

async fn request_method_change(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(order_id_raw): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let session = authenticate_web_mutation(&state, &headers).await?;
    let req: RequestChangeBody = parse_json(&body)?;
    let order_id = parse_uuid(&order_id_raw, "order_id")?;
    let payment_attempt_id = parse_uuid(&req.payment_attempt_id, "payment_attempt_id")?;
    if req.method.is_stripe() && !crate::stripe_order::enabled(&state) {
        return Err(ApiError::not_found("Stripe order checkout is disabled"));
    }
    let gateway = StoreCancellationGateway::new(&state)?;
    let principal = session.principal()?;
    let view = request_change(
        &state.pool,
        &principal,
        order_id,
        payment_attempt_id,
        req.method,
        &gateway,
    )
    .await
    .map_err(map_change_error)?;
    Ok(json_response(
        StatusCode::ACCEPTED,
        &change_json(view),
        None,
    ))
}

async fn read_change_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(order_id_raw): Path<String>,
) -> Result<Response, ApiError> {
    let session = authenticate_web_session(&state, &headers).await?;
    let order_id = parse_uuid(&order_id_raw, "order_id")?;
    let gateway = StoreCancellationGateway::new(&state)?;
    let principal = session.principal()?;
    let view = change_status(&state.pool, &principal, order_id, &gateway)
        .await
        .map_err(map_change_error)?;
    Ok(json_response(StatusCode::OK, &change_json(view), None))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfirmChangeBody {
    method: PaymentMethod,
    action_ref: String,
}

async fn confirm_method_change(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(order_id_raw): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let session = authenticate_web_mutation(&state, &headers).await?;
    let req: ConfirmChangeBody = parse_json(&body)?;
    if req.method.is_stripe() && !crate::stripe_order::enabled(&state) {
        return Err(ApiError::not_found("Stripe order checkout is disabled"));
    }
    let order_id = parse_uuid(&order_id_raw, "order_id")?;
    let action_ref = parse_uuid(&req.action_ref, "action_ref")?;
    let principal = session.principal()?;
    confirm_change(&state.pool, &principal, order_id, action_ref, req.method)
        .await
        .map_err(map_change_error)?;

    let payment = load_current_payment_json(&state, &session, order_id, false).await?;
    let order = load_owned_order_json(&state, &session, order_id).await?;
    let _ = append_session_event(
        &state.pool,
        session.session_id,
        "order.updated",
        Some(&order_id.to_string()),
        Uuid::new_v4(),
        &json!({
            "order_id": order_id.to_string(),
            "status": order["status"],
            "amount_minor": order["amount_minor"],
            "currency": order["currency"],
            "mode": payment["mode"],
        }),
    )
    .await;
    Ok(json_response(StatusCode::OK, &payment, None))
}
