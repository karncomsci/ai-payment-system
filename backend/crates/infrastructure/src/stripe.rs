use std::{
    env,
    io::Write,
    process::{Command, Stdio},
};

use serde::Deserialize;
use url::{Url, form_urlencoded::Serializer};

const SESSIONS: &str = "https://api.stripe.com/v1/checkout/sessions";
const API_VERSION: &str = "2026-03-25.dahlia";

#[derive(Debug, thiserror::Error)]
#[error("Stripe test request unavailable")]
pub struct StripeError;

pub struct Stripe {
    key: String,
    pub publishable_key: String,
    origin: String,
}

impl Stripe {
    pub fn for_orders(origin: &str) -> Option<Self> {
        (env::var("STRIPE_ORDER_TEST_ENABLED").as_deref() == Ok("true"))
            .then(|| Self::test(origin))
            .flatten()
    }

    pub fn test(origin: &str) -> Option<Self> {
        let key = env::var("STRIPE_SECRET_KEY").ok()?;
        let publishable_key = env::var("STRIPE_PUBLISHABLE_KEY").ok()?;
        let parsed = Url::parse(origin).ok()?;
        if !identifier(&key, "sk_test_")
            || !identifier(&publishable_key, "pk_test_")
            || parsed.scheme() != "https"
            || parsed.origin().ascii_serialization() != origin
        {
            return None;
        }
        Some(Self {
            key,
            publishable_key,
            origin: origin.to_owned(),
        })
    }

    pub fn form(&self, reference: &str) -> Serializer<'static, String> {
        let mut form = Serializer::new(String::new());
        form.extend_pairs([
            ("ui_mode", "form"),
            ("mode", "payment"),
            ("billing_address_collection", "auto"),
            ("phone_number_collection[enabled]", "false"),
            ("automatic_tax[enabled]", "false"),
            ("submit_type", "auto"),
            ("integration_identifier", "custom_embedded_web_0001"),
            ("client_reference_id", reference),
        ]);
        form.append_pair(
            "return_url",
            &format!(
                "{}/stripe-checkout/return?session_id={{CHECKOUT_SESSION_ID}}",
                self.origin
            ),
        );
        form
    }

    pub async fn create(
        &self,
        form: String,
        idempotency_key: String,
    ) -> Result<Session, StripeError> {
        self.request(SESSIONS.to_owned(), Some((form, idempotency_key)))
            .await
    }

    pub async fn get(&self, id: &str) -> Result<Session, StripeError> {
        if !identifier(id, "cs_test_") {
            return Err(StripeError);
        }
        self.request(
            format!("{SESSIONS}/{id}?expand%5B%5D=payment_intent.latest_charge"),
            None,
        )
        .await
    }

    pub async fn expire(&self, id: &str) -> Result<(), StripeError> {
        if !identifier(id, "cs_test_") {
            return Err(StripeError);
        }
        self.request(
            format!("{SESSIONS}/{id}/expire"),
            Some((String::new(), format!("expire:{id}"))),
        )
        .await
        .map(|_| ())
    }

    async fn request(
        &self,
        url: String,
        create: Option<(String, String)>,
    ) -> Result<Session, StripeError> {
        let key = self.key.clone();
        tokio::task::spawn_blocking(move || {
            let mut config = format!("url = \"{url}\"\nheader = \"Authorization: Bearer {key}\"\nheader = \"Stripe-Version: {API_VERSION}\"\n");
            if let Some((body, idempotency_key)) = create {
                config.push_str(&format!("header = \"Idempotency-Key: {idempotency_key}\"\nheader = \"Content-Type: application/x-www-form-urlencoded\"\ndata-raw = \"{body}\"\n"));
            }
            // Keep the validated test key on stdin and out of command arguments and logs.
            let mut process = Command::new("curl")
                .args(["--disable", "--config", "-", "--proto", "=https", "--silent", "--fail", "--max-time", "15", "--max-filesize", "262144"])
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
                .spawn().map_err(|_| StripeError)?;
            let written = process.stdin.take().expect("piped stdin").write_all(config.as_bytes());
            let output = process.wait_with_output().map_err(|_| StripeError)?;
            if written.is_err() || !output.status.success() { return Err(StripeError); }
            serde_json::from_slice(&output.stdout).map_err(|_| StripeError)
        }).await.map_err(|_| StripeError)?
    }
}

pub fn identifier(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(|suffix| {
        !suffix.is_empty()
            && suffix.len() <= 240
            && suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}

#[derive(Deserialize)]
pub struct Session {
    pub id: String,
    pub client_secret: Option<String>,
    pub client_reference_id: Option<String>,
    pub livemode: bool,
    pub status: String,
    pub payment_status: String,
    pub amount_total: Option<i64>,
    pub currency: Option<String>,
    pub expires_at: i64,
    pub payment_intent: Option<PaymentIntentRef>,
}

impl Session {
    pub fn owned_by(&self, reference: &str) -> bool {
        !self.livemode
            && identifier(&self.id, "cs_test_")
            && self.client_reference_id.as_deref() == Some(reference)
    }

    pub fn verified_paid_intent(&self, amount: i64, currency: &str) -> Option<&PaymentIntent> {
        let Some(PaymentIntentRef::Expanded(intent)) = &self.payment_intent else {
            return None;
        };
        let charge = intent.latest_charge.as_ref()?;
        (self.status == "complete"
            && self.payment_status == "paid"
            && identifier(&intent.id, "pi_")
            && !intent.livemode
            && intent.status == "succeeded"
            && intent.amount_received == amount
            && intent.currency.eq_ignore_ascii_case(currency)
            && charge.paid
            && charge.status == "succeeded")
            .then_some(intent)
    }

    pub fn expired_unpayable(&self) -> bool {
        self.status == "expired"
            && self.payment_status == "unpaid"
            && match self.payment_intent.as_ref() {
                None => true,
                Some(PaymentIntentRef::Expanded(intent)) => {
                    identifier(&intent.id, "pi_")
                        && !intent.livemode
                        && intent.status == "canceled"
                        && intent.amount_received == 0
                }
                Some(PaymentIntentRef::Id(_)) => false,
            }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
pub enum PaymentIntentRef {
    Expanded(PaymentIntent),
    Id(String),
}

#[derive(Deserialize)]
pub struct PaymentIntent {
    pub id: String,
    pub status: String,
    pub amount_received: i64,
    pub currency: String,
    pub livemode: bool,
    pub latest_charge: Option<Charge>,
}

#[derive(Deserialize)]
pub struct Charge {
    pub paid: bool,
    pub status: String,
}
