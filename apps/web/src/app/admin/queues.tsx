"use client";

import { FormEvent, useEffect, useState } from "react";

type Order = {
  id: string; status: string; channel: string; amount_minor: number; mode: string;
  payment_status: string | null; reconciliation: string | null;
};
type Ticket = {
  id: string; order_id: string | null; reason: string; state: string;
  response: string | null; context: string[];
};

const ADMIN_API = "/api/v1/admin";
const baht = new Intl.NumberFormat("th-TH", { style: "currency", currency: "THB" });
const reasons: Record<string, string> = {
  CUSTOMER_REQUEST: "ลูกค้าขอคุยกับพนักงาน",
  UNRESOLVED_QUESTION: "ผู้ช่วยส่งต่อคำถาม",
  PAYMENT_REVIEW: "ตรวจสอบการชำระเงิน",
};

function useQueue<T>(
  path: string,
  field: string,
  csrf: string,
  onUnauthorized: () => void,
) {
  const [entries, setEntries] = useState<T[] | null>(null);
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState(false);
  const [revision, setRevision] = useState(0);

  useEffect(() => {
    const controller = new AbortController();
    async function load() {
      try {
        const response = await fetch(`${ADMIN_API}${path}`, { signal: controller.signal });
        if (response.status === 401) {
          setEntries(null);
          onUnauthorized();
          return;
        }
        if (!response.ok) throw new Error();
        const data: Record<string, T[]> = await response.json();
        setEntries(data[field]);
      } catch {
        if (!controller.signal.aborted) setNotice("โหลดรายการไม่ได้ กรุณาตรวจสอบเซสชันและสิทธิ์");
      }
    }
    void load();
    return () => controller.abort();
  }, [path, field, revision, onUnauthorized]);

  function reload() {
    setRevision((value) => value + 1);
  }

  async function update(action: string, success: string, body?: object) {
    setBusy(true);
    setNotice("");
    let unauthorized = false;
    try {
      const response = await fetch(`${ADMIN_API}${path}${action}`, {
        method: "POST",
        headers: { "Content-Type": "application/json", "X-CSRF-Token": csrf },
        body: body ? JSON.stringify(body) : undefined,
      });
      if (response.status === 401) {
        unauthorized = true;
        setEntries(null);
        onUnauthorized();
        return;
      }
      if (!response.ok) throw new Error();
      setNotice(success);
    } catch {
      setNotice("ดำเนินการไม่ได้ กรุณาตรวจสอบรายการล่าสุด");
    } finally {
      setBusy(false);
      if (!unauthorized) reload();
    }
  }

  return { entries, notice, busy, reload, update };
}

export function AdminOrders({
  csrf,
  onUnauthorized,
}: {
  csrf: string;
  onUnauthorized: () => void;
}) {
  const queue = useQueue<Order>("/orders", "orders", csrf, onUnauthorized);
  return (
    <section className="panel admin-content">
      <h2>คำสั่งซื้อและการกระทบยอด</h2>
      {queue.notice && <p role="status">{queue.notice}</p>}
      <button type="button" className="outline-button" onClick={queue.reload}>โหลดข้อมูลล่าสุด</button>
      {queue.entries?.length === 0 && <p>ยังไม่มีคำสั่งซื้อ</p>}
      <ul className="admin-entries">
        {queue.entries?.map((order) => (
          <li key={order.id}>
            <p><strong>{baht.format(order.amount_minor / 100)}</strong> · {order.status} · {order.channel}</p>
            <p className="order-ref">{order.id}</p>
            <p>การชำระเงิน {order.payment_status ?? "—"} · {order.mode}</p>
            {order.reconciliation && <p>คำขอตรวจสอบ {order.reconciliation}</p>}
            {order.mode === "mock" && ["PENDING_PAYMENT", "REVIEW_REQUIRED"].includes(order.status) && (
              <button type="button" className="outline-button" disabled={queue.busy}
                onClick={() => void queue.update(`/${order.id}/reconcile`, "รับคำขอตรวจสอบแล้ว")}>
                ตรวจสอบกับผู้ให้บริการ
              </button>
            )}
          </li>
        ))}
      </ul>
    </section>
  );
}

export function AdminHandoff({
  csrf,
  onUnauthorized,
}: {
  csrf: string;
  onUnauthorized: () => void;
}) {
  const queue = useQueue<Ticket>("/handoff", "tickets", csrf, onUnauthorized);
  function close(event: FormEvent<HTMLFormElement>, id: string) {
    event.preventDefault();
    void queue.update(`/${id}/close`, "ส่งคำตอบและปิดงานแล้ว", {
      response: new FormData(event.currentTarget).get("response"),
    });
  }

  return (
    <section className="panel admin-content">
      <h2>คิวส่งต่อพนักงาน</h2>
      {queue.notice && <p role="status">{queue.notice}</p>}
      <button type="button" className="outline-button" onClick={queue.reload}>โหลดข้อมูลล่าสุด</button>
      {queue.entries?.length === 0 && <p>ยังไม่มีงานส่งต่อ</p>}
      <ul className="admin-entries">
        {queue.entries?.map((ticket) => (
          <li key={ticket.id}>
            <p><strong>{reasons[ticket.reason] ?? ticket.reason}</strong> · {ticket.state}</p>
            {ticket.order_id && <p className="order-ref">คำสั่งซื้อ {ticket.order_id}</p>}
            {ticket.response && <p>{ticket.response}</p>}
            {ticket.state === "OPEN" && (
              <button type="button" className="outline-button" disabled={queue.busy}
                onClick={() => void queue.update(`/${ticket.id}/claim`, "รับงานแล้ว")}>รับงาน</button>
            )}
            {ticket.state === "ASSIGNED" && (
              <>
                {ticket.context.length > 0 && (
                  <details>
                    <summary>ข้อความล่าสุด</summary>
                    <ul className="admin-entries">{ticket.context.map((text, index) => <li key={index}>{text}</li>)}</ul>
                  </details>
                )}
                <form className="address-form" onSubmit={(event) => close(event, ticket.id)}>
                  <label>คำตอบถึงลูกค้า<textarea name="response" maxLength={500} required /></label>
                  <button type="submit" className="primary-button" disabled={queue.busy}>ส่งคำตอบและปิดงาน</button>
                </form>
              </>
            )}
          </li>
        ))}
      </ul>
    </section>
  );
}
