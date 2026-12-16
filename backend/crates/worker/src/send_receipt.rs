//! One-shot receipt email sender with PDF attachment and zero email persistence (T058).

use application::receipt::{ReceiptData, render_receipt_pdf, validate_email};
use infrastructure::mailer::{MailerError, ReceiptMailer};

#[derive(Debug, Eq, PartialEq, thiserror::Error)]
pub enum SendReceiptError {
    #[error("invalid email format")]
    InvalidEmail,
    #[error(transparent)]
    Mailer(#[from] MailerError),
}

/// Validate email format, render PDF from verified `ReceiptData`, and attempt delivery ONCE.
/// Never retries automatically and never stores the recipient email in PostgreSQL.
pub async fn send_receipt_once<M: ReceiptMailer>(
    mailer: &M,
    receipt: &ReceiptData,
    to_email: &str,
) -> Result<Vec<u8>, SendReceiptError> {
    if !validate_email(to_email) {
        return Err(SendReceiptError::InvalidEmail);
    }
    let pdf = render_receipt_pdf(receipt);
    let subject = format!("Saidee Store Receipt - Order {}", receipt.order_id);
    let body = format!(
        "Thank you for your order {}. Your PDF receipt is attached.",
        receipt.order_id
    );
    let filename = format!("receipt-{}.pdf", receipt.order_id);
    mailer
        .send_receipt_email(to_email, &subject, &body, &filename, &pdf)
        .await?;
    Ok(pdf)
}
