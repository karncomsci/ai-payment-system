import { useState } from "react";
import { baht, type Action, type Language, type Method, type Quote } from "../lib/checkout";

const methods: Array<{ method: Method; th: string; en: string; hintTh: string; hintEn: string }> = [
  { method: "LINK", th: "Payment Link", en: "Payment Link", hintTh: "เปิดลิงก์ชำระเงินทดสอบ", hintEn: "Open a mock checkout link" },
  { method: "PROMPTPAY_QR", th: "PromptPay QR", en: "PromptPay QR", hintTh: "แสดง QR จำลองบนเว็บ", hintEn: "Show a mock QR on this page" },
  { method: "STRIPE", th: "Stripe Checkout", en: "Stripe Checkout", hintTh: "ชำระด้วยบัตรทดสอบของ Stripe", hintEn: "Pay using a Stripe test card" },
  { method: "STRIPE_PROMPTPAY", th: "Stripe PromptPay", en: "Stripe PromptPay", hintTh: "เปิด QR ทดสอบของ Stripe", hintEn: "Open the Stripe test QR" },
];

export function QuoteReview({ quote, language, busy, onConfirm }: {
  quote: Quote; language: Language; busy: boolean; onConfirm: (action: Action) => void;
}) {
  const th = language === "th";
  const [selected, setSelected] = useState<Method>("LINK");
  const available = methods.filter(({ method }) => quote.actions.some((action) => action.method === method));
  const active = available.some(({ method }) => method === selected) ? selected : available[0]?.method;
  const action = quote.actions.find(({ method }) => method === active);
  const expiry = new Intl.DateTimeFormat(th ? "th-TH" : "en-GB", {
    dateStyle: "short", timeStyle: "short", timeZone: "Asia/Bangkok",
  }).format(new Date(quote.expires_at));
  return (
    <section className="quote-review" data-testid="quote-review" aria-labelledby="quote-heading">
      <h3 id="quote-heading">{th ? "ตรวจสอบยอดก่อนยืนยัน" : "Review your total"}</h3>
      <dl className="quote-breakdown">
        <div><dt>{th ? "ยอดสินค้า" : "Subtotal"}</dt><dd data-testid="quote-subtotal">{baht(quote.subtotal_minor, language)}</dd></div>
        <div><dt>{th ? "ส่วนลด" : "Discount"}</dt><dd data-testid="quote-discount">−{baht(quote.discount_minor, language)}</dd></div>
        <div><dt>{th ? "ค่าจัดส่ง" : "Delivery"}</dt><dd data-testid="quote-shipping">{baht(quote.shipping_minor, language)}</dd></div>
        <div><dt>{quote.tax_policy === "INCLUSIVE" ? (th ? "ภาษีรวมในราคา" : "Tax included") : (th ? "ภาษี" : "Tax")}</dt><dd data-testid="quote-tax">{baht(quote.tax_minor, language)}</dd></div>
        <div className="quote-total"><dt>{th ? "ยอดสุทธิ" : "Total"}</dt><dd data-testid="quote-total">{baht(quote.amount_minor, language)}</dd></div>
      </dl>
      <p className="muted-text" data-testid="quote-expiry">{th ? "ยอดนี้ใช้ได้ถึง" : "Valid until"} <time dateTime={quote.expires_at}>{expiry}</time></p>
      {available.length > 0 && (
        <div className="method-options" role="radiogroup" aria-label={th ? "เลือกวิธีชำระเงิน" : "Choose payment method"}>
          {available.map((option) => {
            const checked = active === option.method;
            return (
              <button key={option.method} type="button" role="radio" aria-checked={checked}
                className={`method-option${checked ? " selected" : ""}`}
                data-testid={`method-option-${option.method}`} disabled={busy}
                onClick={() => setSelected(option.method)}>
                <span className="method-radio" aria-hidden="true">{checked ? "●" : "○"}</span>
                <span>
                  <strong>{th ? option.th : option.en}</strong>
                  <span className="muted-text">{th ? option.hintTh : option.hintEn}</span>
                </span>
              </button>
            );
          })}
        </div>
      )}
      {action && (
        <button type="button" className="primary-button" data-testid={`confirm-method-${action.method}`}
          disabled={busy} onClick={() => onConfirm(action)}>
          {action.method === "LINK"
            ? (th ? "ยืนยันและรับลิงก์ชำระเงิน" : "Confirm and get payment link")
            : action.method === "STRIPE" || action.method === "STRIPE_PROMPTPAY"
              ? (th ? "ยืนยันเพื่อชำระผ่าน Stripe" : "Confirm for Stripe Checkout")
              : (th ? "ยืนยันและรับ PromptPay QR" : "Confirm and get PromptPay QR")}
        </button>
      )}
    </section>
  );
}
