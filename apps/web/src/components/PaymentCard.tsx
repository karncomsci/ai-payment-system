import Link from "next/link";
import {
  baht, otherMethod, validCheckoutUrl, validMockQr,
  type Action, type Change, type Language, type Method, type Order, type Payment,
} from "../lib/checkout";
import { PromptPayCard } from "./PromptPayCard";

function methodLabel(method: Method, th: boolean) {
  switch (method) {
    case "PROMPTPAY_QR": return "PromptPay QR";
    case "STRIPE": return th ? "บัตร Stripe" : "Stripe card";
    case "STRIPE_PROMPTPAY": return "Stripe PromptPay";
    case "LINK": return "Payment Link";
  }
}

export function PaymentCard({ order, payment, change, language, origin, now, busy, onSwitch, onConfirmChange, onOpenReceipt }: {
  order: Order; payment: Payment | null; change: Change | null; language: Language;
  origin: string; now: number; busy: boolean;
  onSwitch: (attemptId: string, method: Method) => void;
  onConfirmChange: (action: Action) => void;
  onOpenReceipt?: () => void;
}) {
  const th = language === "th";
  const href = validCheckoutUrl(payment, order, origin, now);
  const qr = validMockQr(payment, order, now);
  const status = order.status === "PAID" ? (th ? "ชำระแล้ว" : "Paid")
    : order.status === "PENDING_PAYMENT" ? (th ? "รอชำระ" : "Awaiting payment")
    : order.status === "REVIEW_REQUIRED" ? (th ? "อยู่ระหว่างตรวจสอบ" : "Under review")
    : (th ? "ยกเลิกแล้ว" : "Cancelled");
  const pending = order.status === "PENDING_PAYMENT";
  const stripeReady = pending && payment?.mode === "stripe_test"
    && payment.status === "PENDING" && payment.order_id === order.order_id
    && payment.amount_minor === order.amount_minor && payment.currency === order.currency
    && !!payment.expires_at && Date.parse(payment.expires_at) > now;
  const activePayment = payment && ((href && payment.method === "LINK") || (qr && payment.method === "PROMPTPAY_QR"))
    ? payment : null;
  const switchTo = stripeReady && payment.switch_until && Date.parse(payment.switch_until) > now
    ? payment.switch_to
    : activePayment ? otherMethod(activePayment.method) : undefined;
  const changeExpired = !!change?.expires_at && !(Date.parse(change.expires_at) > now);
  const changeExpiry = change?.expires_at
    ? new Intl.DateTimeFormat(th ? "th-TH" : "en-GB", {
      dateStyle: "short", timeStyle: "short", timeZone: "Asia/Bangkok",
    }).format(new Date(change.expires_at))
    : "";
  return (
    <section className="quote-review" aria-labelledby="order-heading">
      <p className="test-tag">TEST</p>
      <h3 id="order-heading">{th ? "คำสั่งซื้อของคุณ" : "Your order"}</h3>
      <p className="order-ref" data-testid="order-id">{order.order_id}</p>
      <p data-testid="order-status" role="status">{status}</p>
      <p className="order-amount">{baht(order.amount_minor, language)}</p>

      {change?.state === "CANCELLING" && (
        <div className="method-change" role="status" data-testid="method-change-status">
          <p className="muted-text">
            {th ? "กำลังยกเลิกรายการชำระเดิมและซ่อนลิงก์/QR เดิมไว้ชั่วคราว" : "Cancelling the previous payment and hiding its link/QR"}
          </p>
        </div>
      )}

      {change?.state === "AWAITING_CONFIRMATION" && change.action && change.expires_at && (
        <div className="method-change method-change-confirm" data-testid="method-change-confirm">
          <h4>{th ? "ยืนยันวิธีชำระใหม่" : "Confirm the new payment method"}</h4>
          <p data-testid="method-change-amount">{th ? "ยอดเดิม" : "Unchanged total"} {baht(order.amount_minor, language)}</p>
          <p>{th ? "วิธีใหม่" : "New method"}: <strong data-testid="method-change-method">{methodLabel(change.action.method, th)}</strong></p>
          <p className="muted-text" data-testid="method-change-expiry">
            {th ? "ยืนยันได้ถึง" : "Confirm by"} <time dateTime={change.expires_at}>{changeExpiry}</time>
          </p>
          {changeExpired ? (
            <p role="status" className="muted-text">{th ? "เวลายืนยันหมดอายุแล้ว กรุณาโหลดสถานะใหม่" : "The confirmation window expired; reload the status."}</p>
          ) : (
            <button type="button" className="primary-button" data-testid="confirm-change-method"
              disabled={busy || !pending} onClick={() => onConfirmChange(change.action!)}>
              {th ? `ยืนยันเปลี่ยนเป็น ${methodLabel(change.action.method, th)}` : `Confirm ${methodLabel(change.action.method, th)}`}
            </button>
          )}
          <p className="muted-text">
            {th ? "ยังไม่มีการสร้างลิงก์หรือ QR ใหม่จนกว่าจะกดยืนยัน" : "No new link or QR is created until you confirm."}
          </p>
        </div>
      )}

      {change?.state === "BLOCKED" && (
        <div className="method-change method-change-blocked" role="status" data-testid="method-change-blocked">
          <p>
            {order.status === "PAID"
              ? (th ? "คำสั่งซื้อนี้ชำระแล้ว จึงไม่สามารถเปลี่ยนวิธีชำระได้" : "This order is already paid, so its payment method cannot change.")
              : (th ? "ไม่สามารถเปลี่ยนวิธีชำระได้ในขณะนี้ ระบบไม่ได้สร้างรายการชำระใหม่" : "The payment method cannot be changed right now; no new payment was created.")}
          </p>
        </div>
      )}

      {!change && href && (
        <a className="primary-button" href={href} data-testid="payment-checkout-link">
          {th ? "เปิดหน้าชำระเงิน TEST" : "Open TEST checkout"}
        </a>
      )}

      {!change && qr && payment && (
        <PromptPayCard qrRef={qr.qrRef} orderId={order.order_id} amountMinor={order.amount_minor}
          expiresAt={qr.expiresAt} language={language} now={now} />
      )}

      {!change && stripeReady && (
        <Link className="primary-button" href={`/stripe-checkout?order=${encodeURIComponent(order.order_id)}`}>
          {th ? "เปิด Stripe Checkout TEST" : "Open Stripe Checkout TEST"}
        </Link>
      )}

      {!change && !href && !qr && !stripeReady && pending && (
        <p className="muted-text">
          {payment?.status === "EXPIRED" || payment?.status === "FAILED" || payment?.status === "CANCELLED"
            ? (th ? "รายการชำระนี้ใช้ไม่ได้แล้ว" : "This payment is no longer usable")
            : (th ? "กำลังรอการสร้างรายการชำระใหม่" : "Waiting for the payment to be created")}
        </p>
      )}

      {!change && pending && payment && switchTo && (
        <button type="button" className="outline-button" data-testid="switch-method-button"
          disabled={busy} onClick={() => onSwitch(payment.payment_attempt_id, switchTo)}>
          {th
            ? `สลับเป็น ${methodLabel(switchTo, th)}`
            : `Switch to ${methodLabel(switchTo, th)}`}
        </button>
      )}

      {order.status === "PAID" && (
        <div style={{ marginTop: "0.75rem", display: "flex", gap: "0.5rem", flexWrap: "wrap" }}>
          <a
            className="primary-button"
            href={`/api/v1/orders/${encodeURIComponent(order.order_id)}/receipt`}
            target="_blank"
            rel="noopener noreferrer"
            data-testid="card-print-receipt"
          >
            {th ? "พิมพ์ใบเสร็จ (PDF)" : "Print receipt (PDF)"}
          </a>
          {onOpenReceipt && (
            <button type="button" className="outline-button" data-testid="reopen-receipt-prompt" onClick={onOpenReceipt}>
              {th ? "ส่งใบเสร็จทางอีเมล" : "Email receipt"}
            </button>
          )}
        </div>
      )}
    </section>
  );
}
