"use client";

import { use, useEffect, useState } from "react";
import Link from "next/link";
import { ReceiptPrompt } from "../../../components/ReceiptPrompt";
import { ApiFailure, baht, post, read, type Order } from "../../../lib/checkout";

export default function OrderReceiptPage({
  params,
}: {
  params: Promise<{ id: string }>;
}) {
  const { id } = use(params);
  const [order, setOrder] = useState<Order | null>(null);
  const [csrfToken, setCsrfToken] = useState("");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [showPrompt, setShowPrompt] = useState(true);

  useEffect(() => {
    const abort = new AbortController();
    async function load() {
      try {
        const auth = await post<{ csrf_token: string }>("/sessions", { resume: true });
        if (abort.signal.aborted) return;
        setCsrfToken(auth.csrf_token);
        const latest = await read<Order>(`/orders/${encodeURIComponent(id)}`, abort.signal);
        if (abort.signal.aborted) return;
        setOrder(latest);
      } catch (failure) {
        if (abort.signal.aborted) return;
        if (failure instanceof ApiFailure && (failure.status === 401 || failure.status === 404)) {
          setError("ไม่พบคำสั่งซื้อนี้ในเซสชันปัจจุบัน");
        } else {
          setError("ไม่สามารถโหลดข้อมูลคำสั่งซื้อได้ กรุณาลองใหม่");
        }
      } finally {
        if (!abort.signal.aborted) setLoading(false);
      }
    }
    void load();
    return () => abort.abort();
  }, [id]);

  return (
    <main style={{ maxWidth: "42rem", margin: "2rem auto", padding: "1rem" }}>
      <p><Link href="/">← กลับหน้าร้านค้า</Link></p>
      <section className="panel" style={{ marginTop: "1rem", padding: "1.5rem" }}>
        <h1>สถานะคำสั่งซื้อและใบเสร็จ</h1>
        {loading && <p role="status">กำลังโหลดข้อมูลคำสั่งซื้อ...</p>}
        {error && <p role="alert" className="shop-error">{error}</p>}
        {order && (
          <div>
            <p>หมายเลขคำสั่งซื้อ: <strong data-testid="order-id">{order.order_id}</strong></p>
            <p>สถานะ: <strong data-testid="order-status">{order.status}</strong></p>
            <p>ยอดรวม: <strong>{baht(order.amount_minor, "th")}</strong></p>
            {order.status === "PAID" && (
              <div style={{ marginTop: "1rem", display: "flex", gap: "0.75rem", flexWrap: "wrap" }}>
                <a
                  href={`/api/v1/orders/${encodeURIComponent(order.order_id)}/receipt`}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="primary-button"
                  data-testid="order-page-print-receipt"
                >
                  พิมพ์ / ดาวน์โหลดใบเสร็จ (PDF)
                </a>
                {!showPrompt && (
                  <button
                    type="button"
                    className="outline-button"
                    onClick={() => setShowPrompt(true)}
                  >
                    ส่งใบเสร็จทางอีเมล
                  </button>
                )}
              </div>
            )}
          </div>
        )}
      </section>
      {order && order.status === "PAID" && showPrompt && (
        <ReceiptPrompt
          order={order}
          getCsrfToken={() => csrfToken}
          language="th"
          onDismiss={() => setShowPrompt(false)}
        />
      )}
    </main>
  );
}
