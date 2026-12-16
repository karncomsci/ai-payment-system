#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PaymentMethod {
    Link,
    PromptpayQr,
    Stripe,
    StripePromptpay,
}

pub const STRIPE_HOLD_MINUTES: i32 = 35;
// Stripe requires 30 minutes. Leave a minute for the post-commit worker request.
pub const STRIPE_CREATION_LEAD_MINUTES: i64 = 31;

impl PaymentMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Link => "LINK",
            Self::PromptpayQr => "PROMPTPAY_QR",
            Self::Stripe => "STRIPE",
            Self::StripePromptpay => "STRIPE_PROMPTPAY",
        }
    }

    pub fn is_stripe(self) -> bool {
        matches!(self, Self::Stripe | Self::StripePromptpay)
    }
}

impl std::str::FromStr for PaymentMethod {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "LINK" => Ok(Self::Link),
            "PROMPTPAY_QR" => Ok(Self::PromptpayQr),
            "STRIPE" => Ok(Self::Stripe),
            "STRIPE_PROMPTPAY" => Ok(Self::StripePromptpay),
            _ => Err(()),
        }
    }
}
