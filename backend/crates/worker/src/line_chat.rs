//! LINE OA 1:1 chat & postback handler wired to shared application services (T043 / T048).
//!
//! Enforces FR-001, FR-004, FR-005, L1–L4, E05, E07, E08, E10:
//! - Only `LINK` is offered and accepted on LINE OA (`PROMPTPAY_QR` is rejected).
//! - Typing "ยืนยัน" / "confirm" never creates an order or consent; only a verified postback
//!   `action_ref` bound to `(session, owner, channel='LINE', quote, version, method='LINK')`
//!   can call `application::checkout::confirm_checkout`.
//! - Enqueues `outbox_jobs(kind='delivery_message')` separately from `create_payment`.

use application::{
    cart::update_cart_item,
    checkout::{
        CheckoutError, ConfirmCheckout, PaymentMethod, confirm_checkout, issue_checkout_action,
    },
    quote::{QuoteRequest, create_quote},
};
use infrastructure::line_client::{LineMessagingClient, LineOutboundMessage};
use serde_json::json;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::line_inbox::LineInboxContext;

const QUOTE_TTL_MINUTES: i32 = 10;
const HOLD_MINUTES: i32 = 15;
const FORM_GRANT_TTL_MINUTES: i32 = 15;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LineChatOutcome {
    RepliedText(String),
    QuoteIssued {
        quote_id: Uuid,
        quote_version: i64,
        amount_minor: i64,
        action_ref: Uuid,
    },
    OrderConfirmed {
        order_id: Uuid,
        payment_intent_id: Uuid,
        idempotency_key: Uuid,
        status: String,
    },
    DeliveryQueued {
        order_id: Uuid,
    },
    Rejected {
        reason: &'static str,
    },
}

#[derive(FromRow)]
struct BoundAction {
    quote_id: Uuid,
    quote_version: i64,
}

/// Process a verified LINE inbox event (`message` or `postback`) for one 1:1 LINE session.
pub async fn handle_line_event(
    pool: &PgPool,
    ctx: &LineInboxContext,
) -> Result<LineChatOutcome, String> {
    handle_line_event_with_urls(pool, ctx, "https://localhost:3443", None).await
}

/// Process a verified LINE inbox event with configured HTTPS checkout origin and optional LIFF ID.
pub async fn handle_line_event_with_urls(
    pool: &PgPool,
    ctx: &LineInboxContext,
    checkout_origin: &str,
    liff_id: Option<&str>,
) -> Result<LineChatOutcome, String> {
    let Some(principal) = ctx.principal() else {
        return Ok(LineChatOutcome::Rejected {
            reason: "session expired or unauthorized",
        });
    };

    match ctx.payload.event_type.as_str() {
        "postback" => {
            let Some(data) = ctx.payload.postback_data.as_deref() else {
                return Ok(LineChatOutcome::Rejected {
                    reason: "missing postback data",
                });
            };
            let Some(action_ref) = parse_action_ref(data) else {
                return Ok(LineChatOutcome::Rejected {
                    reason: "invalid postback action_ref",
                });
            };

            // Verify action_ref is bound to this LINE session, owner, channel='LINE', and method='LINK'.
            let bound: Option<BoundAction> = sqlx::query_as(
                "SELECT quote_id, quote_version
                 FROM confirmation_actions
                 WHERE action_hash = sha256(uuid_send($1))
                   AND session_id = $2
                   AND owner_id = $3
                   AND channel = 'LINE'
                   AND method = 'LINK'
                   AND purpose = 'CHECKOUT'",
            )
            .bind(action_ref)
            .bind(ctx.session_id)
            .bind(ctx.owner_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| e.to_string())?;

            let Some(bound) = bound else {
                return Ok(LineChatOutcome::Rejected {
                    reason: "action_ref not owned by this LINE session or not LINK",
                });
            };

            match confirm_checkout(
                pool,
                &principal,
                ConfirmCheckout {
                    quote_id: bound.quote_id,
                    quote_version: bound.quote_version,
                    action_ref,
                    method: PaymentMethod::Link,
                },
                HOLD_MINUTES,
            )
            .await
            {
                Ok(confirmed) => {
                    // Queue decoupled LINE delivery job (separate from create_payment job).
                    let delivery_key = format!("line-link:{}", confirmed.order_id);
                    let _ = sqlx::query(
                        "INSERT INTO outbox_jobs (kind, business_key, payload)
                         VALUES ('delivery_message', $1, $2)
                         ON CONFLICT (kind, business_key) DO NOTHING",
                    )
                    .bind(&delivery_key)
                    .bind(json!({
                        "order_id": confirmed.order_id,
                        "destination": ctx.destination,
                        "user_id": ctx.payload.user_id,
                        "reply_token": ctx.payload.reply_token,
                        "retry_key": Uuid::new_v4(),
                    }))
                    .execute(pool)
                    .await;

                    Ok(LineChatOutcome::OrderConfirmed {
                        order_id: confirmed.order_id,
                        payment_intent_id: confirmed.payment_intent_id,
                        idempotency_key: confirmed.idempotency_key,
                        status: confirmed.status,
                    })
                }
                Err(CheckoutError::Expired) => Ok(LineChatOutcome::Rejected {
                    reason: "quote or confirmation button expired",
                }),
                Err(CheckoutError::OutOfStock) => Ok(LineChatOutcome::Rejected {
                    reason: "out of stock",
                }),
                Err(CheckoutError::InvalidAction) => Ok(LineChatOutcome::Rejected {
                    reason: "invalid confirmation action",
                }),
                Err(err) => Err(err.to_string()),
            }
        }
        "message" => {
            let text = ctx.payload.message_text.as_deref().unwrap_or("").trim();
            let lower = text.to_ascii_lowercase();

            // LINE OA supports Payment Link only; PromptPay QR is rejected with no side effects.
            if lower.contains("promptpay") || lower.contains("qr") {
                return Ok(LineChatOutcome::RepliedText(
                    "ช่องทาง LINE OA รองรับเฉพาะ Payment Link เท่านั้นครับ กรุณายืนยันผ่านปุ่ม Payment Link"
                        .into(),
                ));
            }

            // Typing "ยืนยัน" / "confirm" NEVER creates consent or order — only shows a reminder.
            if text.contains("ยืนยัน") || lower.contains("confirm") {
                return Ok(LineChatOutcome::RepliedText(
                    "กรุณากดปุ่มยืนยันการชำระเงินจากใบเสนอราคา (การพิมพ์คำว่ายืนยันไม่สามารถสร้างคำสั่งซื้อได้)"
                        .into(),
                ));
            }

            // L4: Check existing order status / resend active link safely via line_delivery.
            if text.contains("สถานะ") || text.contains("ขอลิงก์") || lower.contains("status")
            {
                let latest_order: Option<Uuid> = sqlx::query_scalar(
                    "SELECT o.id
                     FROM orders o
                     JOIN carts c ON c.id = o.cart_id
                     WHERE c.session_id = $1 AND o.owner_id = $2 AND o.channel = 'LINE'
                     ORDER BY o.created_at DESC
                     LIMIT 1",
                )
                .bind(ctx.session_id)
                .bind(ctx.owner_id)
                .fetch_optional(pool)
                .await
                .map_err(|e| e.to_string())?;

                if let Some(order_id) = latest_order {
                    let delivery_key = format!("line-status:{}:{}", order_id, ctx.webhook_event_id);
                    let _ = sqlx::query(
                        "INSERT INTO outbox_jobs (kind, business_key, payload)
                         VALUES ('delivery_message', $1, $2)
                         ON CONFLICT (kind, business_key) DO NOTHING",
                    )
                    .bind(&delivery_key)
                    .bind(json!({
                        "order_id": order_id,
                        "destination": ctx.destination,
                        "user_id": ctx.payload.user_id,
                        "reply_token": ctx.payload.reply_token,
                        "retry_key": Uuid::new_v4(),
                    }))
                    .execute(pool)
                    .await;
                    return Ok(LineChatOutcome::DeliveryQueued { order_id });
                }
                return Ok(LineChatOutcome::RepliedText(
                    "ยังไม่มีคำสั่งซื้อในห้องแชทนี้ครับ พิมพ์เช่น 'เสื้อดำ 2' เพื่อเพิ่มสินค้าลงตะกร้าได้เลย".into(),
                ));
            }

            // L2 / L3: Quote request or address form request.
            if text.contains("สรุปยอด")
                || text.contains("ที่อยู่")
                || lower.contains("quote")
                || lower.contains("address")
            {
                let cart_version: Option<i64> = sqlx::query_scalar(
                    "SELECT version FROM carts
                     WHERE id = $1 AND session_id = $2 AND owner_id = $3 AND channel = 'LINE'",
                )
                .bind(ctx.cart_id)
                .bind(ctx.session_id)
                .bind(ctx.owner_id)
                .fetch_optional(pool)
                .await
                .map_err(|e| e.to_string())?;
                let Some(cart_version) = cart_version else {
                    return Ok(LineChatOutcome::RepliedText("ไม่พบตะกร้าสินค้า".into()));
                };

                let item_count: i64 =
                    sqlx::query_scalar("SELECT COUNT(*) FROM cart_items WHERE cart_id = $1")
                        .bind(ctx.cart_id)
                        .fetch_one(pool)
                        .await
                        .map_err(|e| e.to_string())?;
                if item_count == 0 {
                    return Ok(LineChatOutcome::RepliedText(
                        "ตะกร้ายังว่างอยู่ครับ พิมพ์เช่น 'เสื้อดำ 2' เพื่อเลือกสินค้าก่อนสรุปยอดนะครับ".into(),
                    ));
                }

                let saved_addr: Option<Uuid> = if text.contains("ที่อยู่") || lower.contains("address")
                {
                    None
                } else {
                    sqlx::query_scalar(
                        "SELECT id FROM addresses
                         WHERE cart_id = $1 AND owner_id = $2
                         ORDER BY created_at DESC LIMIT 1",
                    )
                    .bind(ctx.cart_id)
                    .bind(ctx.owner_id)
                    .fetch_optional(pool)
                    .await
                    .map_err(|e| e.to_string())?
                };

                if let Some(address_id) = saved_addr {
                    let quote = create_quote(
                        pool,
                        &principal,
                        QuoteRequest {
                            cart_id: ctx.cart_id,
                            cart_version,
                            address_id,
                            shipping_option: "STANDARD",
                            coupon: None,
                        },
                        QUOTE_TTL_MINUTES,
                    )
                    .await
                    .map_err(|e| e.to_string())?;

                    let action_ref = issue_checkout_action(
                        pool,
                        &principal,
                        quote.quote_id,
                        quote.version,
                        PaymentMethod::Link,
                    )
                    .await
                    .map_err(|e| e.to_string())?;

                    return Ok(LineChatOutcome::QuoteIssued {
                        quote_id: quote.quote_id,
                        quote_version: quote.version,
                        amount_minor: quote.amount_minor,
                        action_ref,
                    });
                }

                // Issue one-time LIFF form grant (L2).
                let raw_grant = Uuid::new_v4().to_string();
                sqlx::query(
                    "INSERT INTO form_grants
                        (cart_id, cart_version, owner_id, channel, purpose, token_hash, expires_at)
                     VALUES ($1, $2, $3, 'LINE', 'ADDRESS', sha256(convert_to($4, 'UTF8')),
                             statement_timestamp() + make_interval(mins => $5))",
                )
                .bind(ctx.cart_id)
                .bind(cart_version)
                .bind(ctx.owner_id)
                .bind(&raw_grant)
                .bind(FORM_GRANT_TTL_MINUTES)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;

                let form_url = match liff_id.filter(|s| !s.trim().is_empty()) {
                    Some(id) => format!("https://liff.line.me/{}?grant={raw_grant}", id.trim()),
                    None => format!(
                        "{}/line/address?grant={raw_grant}",
                        checkout_origin.trim_end_matches('/')
                    ),
                };
                return Ok(LineChatOutcome::RepliedText(format!(
                    "[TEST] กรุณากรอกที่อยู่จัดส่งผ่านฟอร์ม LIFF ครั้งเดียวที่ลิงก์นี้:\n{form_url}\nเมื่อบันทึกแล้ว พิมพ์ 'สรุปยอด' ในแชทนี้ได้เลยครับ"
                )));
            }

            // L1: Add / update item quantity in LINE cart (e.g. "เสื้อดำ 2" or "tee-black-m 2").
            if let Some((sku_hint, qty)) = parse_line_cart_intent(text, &lower) {
                let found: Option<(Uuid, String, i64)> = sqlx::query_as(
                    "SELECT v.id, v.sku, v.unit_price_minor
                     FROM variants v
                     WHERE v.sku = $1
                     LIMIT 1",
                )
                .bind(sku_hint)
                .fetch_optional(pool)
                .await
                .map_err(|e| e.to_string())?;

                if let Some((variant_id, sku, unit_price_minor)) = found {
                    let current_ver: i64 =
                        sqlx::query_scalar("SELECT version FROM carts WHERE id = $1")
                            .bind(ctx.cart_id)
                            .fetch_one(pool)
                            .await
                            .map_err(|e| e.to_string())?;
                    match update_cart_item(
                        pool,
                        &principal,
                        ctx.cart_id,
                        variant_id,
                        qty,
                        current_ver,
                    )
                    .await
                    {
                        Ok(_) => {
                            let line_baht = (unit_price_minor * i64::from(qty)) / 100;
                            return Ok(LineChatOutcome::RepliedText(format!(
                                "[TEST] อัปเดตตะกร้าแล้ว: {sku} จำนวน {qty} ชิ้น (฿{line_baht}) พิมพ์ 'สรุปยอด' เพื่อกรอกที่อยู่หรือรับใบเสนอราคาได้เลยครับ"
                            )));
                        }
                        Err(err) => {
                            return Ok(LineChatOutcome::RepliedText(format!(
                                "ไม่สามารถอัปเดตจำนวนสินค้าได้ ({err}) กรุณาลองใหม่อีกครั้งครับ"
                            )));
                        }
                    }
                }
            }

            Ok(LineChatOutcome::RepliedText(
                "ยินดีต้อนรับสู่ Saidee Store บน LINE OA [TEST] พิมพ์เช่น 'เสื้อดำ 2' เพื่อเลือกสินค้า, 'สรุปยอด' เพื่อกรอกที่อยู่/รับปุ่มชำระเงิน หรือ 'สถานะ' เพื่อตรวจคำสั่งซื้อครับ"
                    .into(),
            ))
        }
        _ => Ok(LineChatOutcome::Rejected {
            reason: "unsupported event type",
        }),
    }
}

/// Process a LINE inbox event and send any immediate conversational/quote response via `client`.
pub async fn handle_line_event_and_deliver<C: LineMessagingClient>(
    pool: &PgPool,
    ctx: &LineInboxContext,
    client: &C,
    checkout_origin: &str,
    liff_id: Option<&str>,
) -> Result<(), String> {
    let outcome = handle_line_event_with_urls(pool, ctx, checkout_origin, liff_id).await?;
    let outbound = match outcome {
        LineChatOutcome::RepliedText(text) => Some(LineOutboundMessage {
            text,
            payment_url: None,
            postback_action_ref: None,
        }),
        LineChatOutcome::QuoteIssued {
            amount_minor,
            action_ref,
            ..
        } => {
            let baht = amount_minor / 100;
            Some(LineOutboundMessage {
                text: format!(
                    "[TEST] สรุปยอดคำสั่งซื้อ ฿{baht} (รวมค่าส่งและส่วนลดแล้ว) ชำระผ่าน Payment Link เท่านั้น กรุณากดปุ่มยืนยันด้านล่างภายใน 10 นาทีครับ"
                ),
                payment_url: None,
                postback_action_ref: Some(action_ref),
            })
        }
        LineChatOutcome::Rejected { reason } => Some(LineOutboundMessage {
            text: format!("[TEST] ไม่สามารถทำรายการได้: {reason}"),
            payment_url: None,
            postback_action_ref: None,
        }),
        // OrderConfirmed and DeliveryQueued enqueue decoupled `delivery_message` outbox jobs.
        LineChatOutcome::OrderConfirmed { .. } | LineChatOutcome::DeliveryQueued { .. } => None,
    };

    if let Some(msg) = outbound {
        if let Some(ref reply_token) = ctx.payload.reply_token
            && !reply_token.trim().is_empty()
            && client.reply(reply_token, &msg).await.is_ok()
        {
            return Ok(());
        }
        let _ = client
            .push(&ctx.payload.user_id, Uuid::new_v4(), &msg)
            .await;
    }
    Ok(())
}

fn parse_line_cart_intent(text: &str, lower: &str) -> Option<(&'static str, i32)> {
    let sku =
        if text.contains("เสื้อดำ") || lower.contains("tee-black-m") || lower.contains("black tee")
        {
            "tee-black-m"
        } else if text.contains("ฮู้ด") || lower.contains("hoodie") {
            "hoodie-black-m"
        } else if text.contains("บอมเบอร์") || lower.contains("bomber") {
            "bomber-black-m"
        } else if text.contains("เชิ้ต") || lower.contains("oxford") {
            "oxford-black-m"
        } else {
            return None;
        };

    let qty = text
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .find_map(|digits| digits.parse::<i32>().ok())
        .unwrap_or(1)
        .clamp(1, 5);
    Some((sku, qty))
}

fn parse_action_ref(data: &str) -> Option<Uuid> {
    for pair in data.split('&') {
        if let Some(raw) = pair.strip_prefix("action_ref=") {
            return Uuid::parse_str(raw.trim()).ok();
        }
    }
    None
}
