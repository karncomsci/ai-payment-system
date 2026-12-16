"use client";

import { useRef, useState, type FormEvent } from "react";
import { ApiFailure, baht, post, type Language, type Order } from "../lib/checkout";

const EMAIL_PATTERN = /^[^\s@]+@[^\s@]+\.[^\s@]{2,}$/;

export function ReceiptPrompt({
  order,
  getCsrfToken,
  language,
  onDismiss,
}: {
  order: Order;
  getCsrfToken: () => string;
  language: Language;
  onDismiss: () => void;
}) {
  const th = language === "th";
  const [email, setEmail] = useState("");
  const [sending, setSending] = useState(false);
  const [sent, setSent] = useState(false);
  const [error, setError] = useState("");
  const activeRequest = useRef<{ email: string; id: string } | null>(null);

  if (order.status !== "PAID") return null;

  const receiptHref = `/api/v1/orders/${encodeURIComponent(order.order_id)}/receipt`;

  async function handleSendEmail(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (sending) return;
    const trimmed = email.trim();
    if (!EMAIL_PATTERN.test(trimmed)) {
      setError(th ? "รูปแบบอีเมลไม่ถูกต้อง กรุณาตรวจสอบอีกครั้ง" : "Please enter a valid email address.");
      return;
    }

    setSending(true);
    setError("");
    setSent(false);
    if (!activeRequest.current || activeRequest.current.email !== trimmed) {
      activeRequest.current = {
        email: trimmed,
        id: typeof crypto !== "undefined" && "randomUUID" in crypto
          ? crypto.randomUUID()
          : `req-${Date.now()}`,
      };
    }

    try {
      await post<{ sent: boolean; deduplicated?: boolean }>(
        `/orders/${encodeURIComponent(order.order_id)}/receipt/email`,
        { email: trimmed, request_id: activeRequest.current.id },
        getCsrfToken(),
      );
      setSent(true);
    } catch (failure) {
      if (failure instanceof ApiFailure && failure.code === "INVALID_EMAIL") {
        setError(th ? "รูปแบบอีเมลไม่ถูกต้อง กรุณาตรวจสอบอีกครั้ง" : "Invalid email address.");
      } else {
        setError(
          th
            ? "ไม่สามารถส่งอีเมลใบเสร็จได้ในขณะนี้ กรุณากดพิมพ์ / ดาวน์โหลดใบเสร็จ PDF แทน"
            : "Could not send the receipt email right now. Please download the PDF receipt instead.",
        );
      }
    } finally {
      setSending(false);
    }
  }

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-labelledby="receipt-dialog-title"
      data-testid="receipt-prompt"
      style={{
        position: "fixed",
        inset: 0,
        zIndex: 50,
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: "rgba(15, 23, 42, 0.55)",
        padding: "1rem",
      }}
    >
      <div
        className="panel"
        style={{
          width: "100%",
          maxWidth: "28rem",
          backgroundColor: "#ffffff",
          borderRadius: "0.75rem",
          padding: "1.5rem",
          boxShadow: "0 20px 40px rgba(0, 0, 0, 0.2)",
        }}
      >
        <p className="test-tag">PAID · RECEIPT</p>
        <h2 id="receipt-dialog-title" style={{ marginTop: "0.25rem" }}>
          {th ? "ชำระเงินสำเร็จ — ใบเสร็จรับเงิน" : "Payment complete — Receipt"}
        </h2>
        <p className="muted-text" style={{ marginTop: "0.25rem" }}>
          {th ? "หมายเลขคำสั่งซื้อ" : "Order ID"}: <strong>{order.order_id}</strong>
        </p>
        <p style={{ fontWeight: 600, marginTop: "0.25rem" }}>
          {baht(order.amount_minor, language)}
        </p>

        <div style={{ marginTop: "1rem", display: "flex", gap: "0.75rem", flexWrap: "wrap" }}>
          <a
            href={receiptHref}
            target="_blank"
            rel="noopener noreferrer"
            className="primary-button"
            data-testid="print-receipt-button"
          >
            {th ? "พิมพ์ / ดาวน์โหลดใบเสร็จ (PDF)" : "Print / Download Receipt (PDF)"}
          </a>
        </div>

        <form onSubmit={(event) => { void handleSendEmail(event); }} style={{ marginTop: "1.25rem" }} noValidate>
          <label htmlFor="receipt-email-input" style={{ display: "block", fontWeight: 500 }}>
            {th ? "ส่งใบเสร็จทางอีเมล (ไม่บังคับ)" : "Email receipt (optional)"}
          </label>
          <p className="muted-text" style={{ fontSize: "0.85rem", marginTop: "0.2rem" }}>
            {th
              ? "ระบบจะใช้สำหรับส่งใบเสร็จครั้งนี้เท่านั้น และไม่บันทึกอีเมลลงฐานข้อมูล"
              : "Used only to send this receipt once and never stored in our database."}
          </p>
          <div style={{ display: "flex", gap: "0.5rem", marginTop: "0.5rem" }}>
            <input
              id="receipt-email-input"
              data-testid="receipt-email-input"
              type="email"
              inputMode="email"
              autoComplete="email"
              placeholder="you@example.com"
              value={email}
              disabled={sending}
              onChange={(event) => {
                setEmail(event.target.value);
                setError("");
                setSent(false);
              }}
              style={{ flex: 1 }}
            />
            <button
              type="submit"
              className="outline-button"
              data-testid="send-receipt-email-button"
              disabled={sending || !email.trim()}
            >
              {sending
                ? (th ? "กำลังส่ง..." : "Sending...")
                : (th ? "ส่งอีเมล" : "Send email")}
            </button>
          </div>
          {error && (
            <p role="alert" data-testid="receipt-email-error" className="shop-error" style={{ marginTop: "0.5rem" }}>
              {error}
            </p>
          )}
          {sent && (
            <p role="status" data-testid="receipt-email-success" style={{ marginTop: "0.5rem", color: "#15803d", fontWeight: 500 }}>
              {th ? "ส่งใบเสร็จไปยังอีเมลเรียบร้อยแล้ว" : "Receipt email sent successfully."}
            </p>
          )}
        </form>

        <div style={{ marginTop: "1.25rem", display: "flex", justifyContent: "flex-end" }}>
          <button
            type="button"
            className="outline-button"
            data-testid="dismiss-receipt-prompt"
            onClick={onDismiss}
          >
            {th ? "ปิดหน้าต่าง" : "Close"}
          </button>
        </div>
      </div>
    </div>
  );
}
