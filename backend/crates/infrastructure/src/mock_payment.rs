//! Durable simulator for provider-side acceptance and inquiry.

use chrono::{DateTime, Utc};
use domain::{money::Money, payment::PaymentMethod};
use sqlx::{FromRow, PgPool};
use url::Url;
use uuid::Uuid;

pub struct CreateMockPayment<'a> {
    pub merchant_ref: &'a str,
    pub idempotency_key: Uuid,
    pub order_id: Uuid,
    pub amount_minor: i64,
    pub currency: &'a str,
    pub method: PaymentMethod,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MockArtifact {
    Link { checkout_url: String },
    PromptpayQr { qr_ref: String },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MockPaymentStatus {
    Pending,
    Succeeded,
    Failed,
    Expired,
    Cancelled,
}

#[derive(Debug, Eq, PartialEq)]
pub struct MockPayment {
    pub provider_ref: Uuid,
    pub merchant_ref: String,
    pub order_id: Uuid,
    pub amount_minor: i64,
    pub currency: &'static str,
    pub method: PaymentMethod,
    pub status: MockPaymentStatus,
    pub artifact: Option<MockArtifact>,
    pub expires_at: DateTime<Utc>,
    pub paid_at: Option<DateTime<Utc>>,
}

#[derive(Debug, thiserror::Error)]
pub enum MockPaymentError {
    #[error("mock checkout origin must be an HTTPS origin")]
    InvalidOrigin,
    #[error("invalid mock payment request")]
    InvalidRequest,
    #[error("mock payment reference is already bound to a different request")]
    Conflict,
    #[error("mock provider response timed out")]
    Timeout,
    #[cfg(feature = "mock-test-harness")]
    #[error("the test payment cannot accept this simulated result")]
    OutcomeUnavailable,
    #[error("mock payment storage operation failed")]
    Database(#[from] sqlx::Error),
}

pub struct MockPaymentProvider {
    pool: PgPool,
    checkout_origin: Url,
}

impl MockPaymentProvider {
    /// The checkout origin is configured by the server.
    pub fn new(pool: PgPool, checkout_origin: &str) -> Result<Self, MockPaymentError> {
        let origin = Url::parse(checkout_origin).map_err(|_| MockPaymentError::InvalidOrigin)?;
        if origin.scheme() != "https"
            || origin.host().is_none()
            || !origin.username().is_empty()
            || origin.password().is_some()
            || origin.path() != "/"
            || origin.query().is_some()
            || origin.fragment().is_some()
        {
            return Err(MockPaymentError::InvalidOrigin);
        }
        Ok(Self {
            pool,
            checkout_origin: origin,
        })
    }

    fn checkout_url(&self, order_id: Uuid, provider_ref: Uuid) -> Url {
        let mut url = self.checkout_origin.clone();
        url.set_path("/mock/checkout");
        url.query_pairs_mut()
            .append_pair("order_id", &order_id.to_string())
            .append_pair("checkout_ref", &provider_ref.to_string());
        url
    }

    /// Match the configured HTTPS checkout origin and the bound resource references.
    pub fn owns_checkout_url(&self, url: &str, order_id: Uuid, provider_ref: Uuid) -> bool {
        self.checkout_url(order_id, provider_ref).as_str() == url
    }

    /// Create a pending payment using the committed intent and a trusted server time.
    /// A replay returns the original provider reference and its current status.
    pub async fn create(
        &self,
        request: &CreateMockPayment<'_>,
        now: DateTime<Utc>,
    ) -> Result<MockPayment, MockPaymentError> {
        if request.currency != Money::CURRENCY
            || Money::from_minor(request.amount_minor).is_none()
            || request.merchant_ref.is_empty()
            || request.merchant_ref.trim() != request.merchant_ref
            || request.order_id.is_nil()
            || request.idempotency_key.is_nil()
        {
            return Err(MockPaymentError::InvalidRequest);
        }

        if request.expires_at.timestamp_micros() > now.timestamp_micros() {
            let provider_ref = Uuid::new_v4();
            let checkout_url = match request.method {
                PaymentMethod::Link => Some(self.checkout_url(request.order_id, provider_ref)),
                PaymentMethod::PromptpayQr => None,
                PaymentMethod::Stripe | PaymentMethod::StripePromptpay => {
                    return Err(MockPaymentError::InvalidRequest);
                }
            };

            let mut acceptance = self.pool.begin().await?;
            let accepted: Option<ProviderReceipt> = sqlx::query_as(
                "INSERT INTO mock_provider_payments (provider_ref, merchant_ref, idempotency_key,
                     order_id, amount_minor, method, checkout_url, created_at, expires_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
                 ON CONFLICT DO NOTHING RETURNING *",
            )
            .bind(provider_ref)
            .bind(request.merchant_ref)
            .bind(request.idempotency_key)
            .bind(request.order_id)
            .bind(request.amount_minor)
            .bind(request.method.as_str())
            .bind(checkout_url.as_ref().map(Url::as_str))
            .bind(now)
            .bind(request.expires_at)
            .fetch_optional(&mut *acceptance)
            .await?;
            acceptance.commit().await?;
            if let Some(receipt) = accepted {
                return receipt.payment_at(now);
            }
        }

        // A separate read sees the committed winner after a concurrent insert conflict.
        let receipt: ProviderReceipt = sqlx::query_as(
            "SELECT * FROM mock_provider_payments WHERE idempotency_key = $1 OR merchant_ref = $2",
        )
        .bind(request.idempotency_key)
        .bind(request.merchant_ref)
        .fetch_optional(&self.pool)
        .await?
        .ok_or(MockPaymentError::InvalidRequest)?;
        if receipt.idempotency_key != request.idempotency_key
            || receipt.merchant_ref != request.merchant_ref
            || receipt.order_id != request.order_id
            || receipt.amount_minor != request.amount_minor
            || receipt.method != request.method.as_str()
            || receipt.expires_at.timestamp_micros() != request.expires_at.timestamp_micros()
        {
            return Err(MockPaymentError::Conflict);
        }
        receipt.payment_at(now)
    }

    /// Inquiry returns provider evidence. It never updates the commerce order or inventory.
    pub async fn inquire(
        &self,
        merchant_ref: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<MockPayment>, MockPaymentError> {
        let receipt: Option<ProviderReceipt> =
            sqlx::query_as("SELECT * FROM mock_provider_payments WHERE merchant_ref = $1")
                .bind(merchant_ref)
                .fetch_optional(&self.pool)
                .await?;
        receipt.map(|receipt| receipt.payment_at(now)).transpose()
    }

    /// Attempt to cancel a still-pending provider payment before its expiry.
    /// Returns the authoritative provider state after the attempt; a payment that
    /// was already paid stays `Succeeded` and must be settled by the caller.
    pub async fn cancel_pending(
        &self,
        merchant_ref: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<MockPayment>, MockPaymentError> {
        let mut cancel = self.pool.begin().await?;
        let cancelled: Option<ProviderReceipt> = sqlx::query_as(
            "UPDATE mock_provider_payments SET status = 'CANCELLED'
             WHERE merchant_ref = $1 AND status = 'PENDING'
               AND $2 >= created_at AND $2 < expires_at
             RETURNING *",
        )
        .bind(merchant_ref)
        .bind(now)
        .fetch_optional(&mut *cancel)
        .await?;
        cancel.commit().await?;
        if let Some(receipt) = cancelled {
            return Ok(Some(receipt.payment_at(now)?));
        }
        self.inquire(merchant_ref, now).await
    }
}

#[derive(FromRow)]
struct ProviderReceipt {
    provider_ref: Uuid,
    merchant_ref: String,
    idempotency_key: Uuid,
    order_id: Uuid,
    amount_minor: i64,
    method: String,
    checkout_url: Option<String>,
    status: String,
    expires_at: DateTime<Utc>,
    paid_at: Option<DateTime<Utc>>,
}

impl ProviderReceipt {
    fn payment_at(self, now: DateTime<Utc>) -> Result<MockPayment, MockPaymentError> {
        let status = match self.status.as_str() {
            "PENDING" if now >= self.expires_at => MockPaymentStatus::Expired,
            "PENDING" => MockPaymentStatus::Pending,
            "SUCCEEDED" => MockPaymentStatus::Succeeded,
            "FAILED" => MockPaymentStatus::Failed,
            "CANCELLED" => MockPaymentStatus::Cancelled,
            _ => return Err(sqlx::Error::Protocol("invalid mock provider status".into()).into()),
        };
        let method = match self.method.as_str() {
            "LINK" => PaymentMethod::Link,
            "PROMPTPAY_QR" => PaymentMethod::PromptpayQr,
            _ => return Err(sqlx::Error::Protocol("invalid mock provider method".into()).into()),
        };
        let artifact = if status == MockPaymentStatus::Pending {
            Some(match self.checkout_url {
                Some(checkout_url) => MockArtifact::Link { checkout_url },
                None => MockArtifact::PromptpayQr {
                    qr_ref: format!("TEST-PROMPTPAY-{}", self.provider_ref),
                },
            })
        } else {
            None
        };

        Ok(MockPayment {
            provider_ref: self.provider_ref,
            merchant_ref: self.merchant_ref,
            order_id: self.order_id,
            amount_minor: self.amount_minor,
            currency: Money::CURRENCY,
            method,
            status,
            artifact,
            expires_at: self.expires_at,
            paid_at: self.paid_at,
        })
    }
}

/// Controls available only to test builds. No routes invoke these controls.
#[cfg(feature = "mock-test-harness")]
pub mod test_support {
    use super::*;

    pub enum Outcome {
        Succeeded,
        Failed,
        Cancelled,
    }

    impl MockPaymentProvider {
        /// Lose the response after the provider has committed the accepted payment.
        pub async fn accept_then_timeout(
            &self,
            request: &CreateMockPayment<'_>,
            now: DateTime<Utc>,
        ) -> Result<MockPayment, MockPaymentError> {
            self.create(request, now).await?;
            Err(MockPaymentError::Timeout)
        }

        /// Simulate provider evidence, including late success for reconciliation tests.
        pub async fn record_outcome(
            &self,
            merchant_ref: &str,
            outcome: Outcome,
            at: DateTime<Utc>,
        ) -> Result<MockPayment, MockPaymentError> {
            let status = match outcome {
                Outcome::Succeeded => "SUCCEEDED",
                Outcome::Failed => "FAILED",
                Outcome::Cancelled => "CANCELLED",
            };
            let mut simulation = self.pool.begin().await?;
            let receipt: ProviderReceipt = sqlx::query_as(
                "UPDATE mock_provider_payments SET status = $1,
                     paid_at = CASE WHEN $1 = 'SUCCEEDED' THEN $2 END
                 WHERE merchant_ref = $3 AND status = 'PENDING' AND $2 >= created_at
                     AND ($2 < expires_at OR $1 = 'SUCCEEDED')
                 RETURNING *",
            )
            .bind(status)
            .bind(at)
            .bind(merchant_ref)
            .fetch_optional(&mut *simulation)
            .await?
            .ok_or(MockPaymentError::OutcomeUnavailable)?;
            simulation.commit().await?;
            receipt.payment_at(at)
        }
    }
}
