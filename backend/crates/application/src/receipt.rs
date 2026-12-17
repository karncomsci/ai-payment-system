//! Server-side receipt snapshot loading, email validation, and pure-Rust PDF rendering (T057).
//!
//! Enforces FR-011 and FR-012:
//! - Strictly requires an authenticated owner and a `PAID` order with a committed `settlements` row.
//! - Uses only server-verified order, quote, address, and settlement snapshots (never client input).
//! - Renders a valid `%PDF-1.4` document containing order ID, payment time, items, discount,
//!   shipping, total THB, and shipping address, and NEVER includes payment URLs or QR payloads.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::{cart::cart_scope, identity::Principal};

#[derive(Clone, Debug)]
pub struct ReceiptLine {
    pub sku: String,
    pub name_en: String,
    pub size: String,
    pub quantity: i32,
    pub unit_price_minor: i64,
}

#[derive(Clone, Debug)]
pub struct ReceiptData {
    pub order_id: Uuid,
    pub settled_at: DateTime<Utc>,
    pub subtotal_minor: i64,
    pub discount_minor: i64,
    pub shipping_minor: i64,
    pub tax_minor: i64,
    pub tax_policy: String,
    pub amount_minor: i64,
    pub currency: String,
    pub recipient: String,
    pub address_line: String,
    pub postal_code: String,
    pub items: Vec<ReceiptLine>,
}

#[derive(Debug, thiserror::Error)]
pub enum ReceiptError {
    #[error("order not found")]
    NotFound,
    #[error("receipt is only available for PAID orders")]
    NotPaid,
    #[error("receipt database error: {0}")]
    Database(#[from] sqlx::Error),
}

#[derive(FromRow)]
struct ReceiptHeaderRow {
    order_id: Uuid,
    order_status: String,
    settled_at: Option<DateTime<Utc>>,
    subtotal_minor: i64,
    discount_minor: i64,
    shipping_minor: i64,
    tax_minor: i64,
    tax_policy: String,
    amount_minor: i64,
    currency: String,
    recipient: String,
    address_line: String,
    postal_code: String,
}

#[derive(FromRow)]
struct ReceiptItemRow {
    sku: String,
    name_en: String,
    size: String,
    quantity: i32,
    unit_price_minor: i64,
}

/// Load a verified receipt snapshot for an authenticated owner's `PAID` order.
pub async fn build_receipt_for_owner(
    pool: &PgPool,
    principal: &Principal<'_>,
    order_id: Uuid,
) -> Result<ReceiptData, ReceiptError> {
    let (session_id, owner_id, channel) = cart_scope(principal).ok_or(ReceiptError::NotFound)?;

    let row: Option<ReceiptHeaderRow> = sqlx::query_as(
        "SELECT o.id AS order_id,
                o.status AS order_status,
                s.settled_at,
                q.subtotal_minor,
                q.discount_minor,
                q.shipping_minor,
                q.tax_minor,
                q.tax_policy,
                o.amount_minor,
                o.currency,
                a.recipient,
                a.address_line,
                a.postal_code
         FROM orders o
         JOIN carts c ON c.id = o.cart_id
         JOIN quotes q ON q.id = o.quote_id
         JOIN addresses a ON a.id = q.address_ref
         LEFT JOIN settlements s ON s.order_id = o.id
         WHERE o.id = $1
           AND o.owner_id = $2
           AND o.channel = $3
           AND c.session_id = $4",
    )
    .bind(order_id)
    .bind(owner_id)
    .bind(channel)
    .bind(session_id)
    .fetch_optional(pool)
    .await?;

    let Some(header) = row else {
        return Err(ReceiptError::NotFound);
    };
    if header.order_status != "PAID" {
        return Err(ReceiptError::NotPaid);
    }
    let Some(settled_at) = header.settled_at else {
        return Err(ReceiptError::NotPaid);
    };

    let items: Vec<ReceiptItemRow> = sqlx::query_as(
        "SELECT v.sku, p.name_en, v.size, oi.quantity, oi.unit_price_minor
         FROM order_items oi
         JOIN variants v ON v.id = oi.variant_id
         JOIN products p ON p.id = v.product_id
         WHERE oi.order_id = $1
         ORDER BY v.sku",
    )
    .bind(order_id)
    .fetch_all(pool)
    .await?;

    Ok(ReceiptData {
        order_id: header.order_id,
        settled_at,
        subtotal_minor: header.subtotal_minor,
        discount_minor: header.discount_minor,
        shipping_minor: header.shipping_minor,
        tax_minor: header.tax_minor,
        tax_policy: header.tax_policy,
        amount_minor: header.amount_minor,
        currency: header.currency,
        recipient: header.recipient,
        address_line: header.address_line,
        postal_code: header.postal_code,
        items: items
            .into_iter()
            .map(|i| ReceiptLine {
                sku: i.sku,
                name_en: i.name_en,
                size: i.size,
                quantity: i.quantity,
                unit_price_minor: i.unit_price_minor,
            })
            .collect(),
    })
}

/// Strict email validation (rejects whitespace, control chars, CRLF injection, missing TLD).
pub fn validate_email(email: &str) -> bool {
    let trimmed = email.trim();
    if trimmed.is_empty() || trimmed.len() > 254 || trimmed != email {
        return false;
    }
    if trimmed.bytes().any(|b| b <= 0x20 || b >= 0x7f) {
        return false;
    }
    let Some((local, domain)) = trimmed.split_once('@') else {
        return false;
    };
    if local.is_empty() || local.len() > 64 || domain.is_empty() || domain.contains('@') {
        return false;
    }
    if local.starts_with('.') || local.ends_with('.') || local.contains("..") {
        return false;
    }
    if !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
        || domain.contains("..")
    {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.last().is_none_or(|tld| tld.len() < 2) {
        return false;
    }
    labels.iter().all(|label| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

fn format_minor_thb(minor: i64) -> String {
    format!("{}.{:02}", minor / 100, (minor % 100).abs())
}

fn pdf_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            c if c.is_ascii() && (0x20..=0x7e).contains(&(c as u32)) => out.push(c),
            _ => out.push('?'),
        }
    }
    out
}

/// Render a standards-compliant `%PDF-1.4` receipt document from verified `ReceiptData`.
pub fn render_receipt_pdf(receipt: &ReceiptData) -> Vec<u8> {
    let mut lines = vec![
        "Saidee Store - Payment Receipt (TEST)".to_owned(),
        "------------------------------------------------------------".to_owned(),
        format!("Order ID: {}", receipt.order_id),
        format!("Paid At: {}", receipt.settled_at.to_rfc3339()),
        format!("Currency: {}", receipt.currency),
        String::new(),
        "Items:".to_owned(),
    ];
    for item in &receipt.items {
        lines.push(format!(
            "  - {} ({}, {}) x{} @ {} THB",
            item.name_en,
            item.sku,
            item.size,
            item.quantity,
            format_minor_thb(item.unit_price_minor)
        ));
    }
    lines.push(String::new());
    lines.push(format!(
        "Subtotal: {} THB",
        format_minor_thb(receipt.subtotal_minor)
    ));
    lines.push(format!(
        "Discount: -{} THB",
        format_minor_thb(receipt.discount_minor)
    ));
    lines.push(format!(
        "Shipping: {} THB",
        format_minor_thb(receipt.shipping_minor)
    ));
    lines.push(format!(
        "Tax ({}): {} THB",
        receipt.tax_policy,
        format_minor_thb(receipt.tax_minor)
    ));
    lines.push(format!(
        "Total Paid: {} {}",
        format_minor_thb(receipt.amount_minor),
        receipt.currency
    ));
    lines.push(String::new());
    lines.push(format!("Ship To: {}", receipt.recipient));
    lines.push(format!(
        "Address: {} {}",
        receipt.address_line, receipt.postal_code
    ));

    let mut content = String::from("BT\n/F1 11 Tf\n50 760 Td\n16 TL\n");
    for (idx, line) in lines.iter().enumerate() {
        if idx > 0 {
            content.push_str("T*\n");
        }
        content.push('(');
        content.push_str(&pdf_escape(line));
        content.push_str(") Tj\n");
    }
    content.push_str("ET\n");

    let mut pdf = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.4\n");

    let mut offsets = [0usize; 6];

    offsets[1] = pdf.len();
    pdf.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");

    offsets[2] = pdf.len();
    pdf.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");

    offsets[3] = pdf.len();
    pdf.extend_from_slice(
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n",
    );

    offsets[4] = pdf.len();
    pdf.extend_from_slice(
        b"4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n",
    );

    offsets[5] = pdf.len();
    let stream_header = format!("5 0 obj\n<< /Length {} >>\nstream\n", content.len());
    pdf.extend_from_slice(stream_header.as_bytes());
    pdf.extend_from_slice(content.as_bytes());
    pdf.extend_from_slice(b"endstream\nendobj\n");

    let xref_offset = pdf.len();
    pdf.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
    for offset in offsets.iter().skip(1) {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n").as_bytes(),
    );
    pdf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_email_addresses_strictly() {
        assert!(validate_email("buyer@example.com"));
        assert!(validate_email("first.last+tag@sub.example.co.th"));
        assert!(!validate_email(""));
        assert!(!validate_email("not-an-email"));
        assert!(!validate_email("a@b"));
        assert!(!validate_email(
            "buyer@example.com\r\nBcc: evil@example.com"
        ));
        assert!(!validate_email(" buyer@example.com"));
    }
}
