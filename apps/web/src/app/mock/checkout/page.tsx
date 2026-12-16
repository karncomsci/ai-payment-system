"use client";

import Link from "next/link";
import { useEffect, useState } from "react";
import { baht, read, validCheckoutUrl, type Order, type Payment } from "../../../lib/checkout";

function readUuidParam(name: string): string | null {
  const value = new URL(window.location.href).searchParams.get(name);
  return value && /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(value) ? value : null;
}

interface CheckoutView {
  order_id: string;
  amount_minor: number;
}

export default function MockCheckout() {
  const [view, setView] = useState<CheckoutView | "loading" | "unavailable">("loading");
  useEffect(() => {
    const abort = new AbortController();
    const orderId = readUuidParam("order_id");
    let timer: ReturnType<typeof setTimeout>;

    async function verify() {
      if (!orderId) {
        setView("unavailable");
        return;
      }

      try {
        const [order, payment] = await Promise.all([
          read<Order>(`/orders/${orderId}`, abort.signal),
          read<Payment>(`/orders/${orderId}/payment`, abort.signal),
        ]);
        if (abort.signal.aborted) return;
        const verified = validCheckoutUrl(payment, order, window.location.origin);
        if (verified !== window.location.href) {
          setView("unavailable");
          return;
        }
        setView({
          order_id: order.order_id,
          amount_minor: order.amount_minor,
        });
        timer = setTimeout(verify, 1500);
      } catch {
        if (!abort.signal.aborted) setView("unavailable");
      }
    }
    void verify();
    return () => {
      abort.abort();
      clearTimeout(timer);
    };
  }, []);

  return (
    <main className="checkout-page">
      {typeof view !== "string" ? (
        <section className="panel checkout-panel" data-testid="mock-checkout-card">
          <span className="test-tag">TEST · ไม่ใช่เงินจริง</span>
          <h1>ชำระเงินแบบทดสอบ</h1>
          <p className="order-ref">{view.order_id}</p>
          <p className="order-amount">{baht(view.amount_minor, "th")}</p>
          <p>รอผลจากระบบชำระเงินจำลอง</p>
          <Link className="primary-button" href={`/?order=${encodeURIComponent(view.order_id)}`}>
            กลับไปตรวจสถานะคำสั่งซื้อ
          </Link>
        </section>
      ) : view === "loading" ? (
        <p role="status">กำลังตรวจลิงก์ชำระเงิน</p>
      ) : (
        <section className="panel checkout-panel" data-testid="mock-checkout-unauthorized">
          <h1>เปิดลิงก์ชำระเงินไม่ได้</h1>
          <p>กรุณากลับไปตรวจคำสั่งซื้อจากหน้าร้านครับ</p>
          <Link className="primary-button" href="/">
            กลับหน้าร้าน
          </Link>
        </section>
      )}
    </main>
  );
}
