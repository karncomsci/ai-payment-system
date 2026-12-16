"use client";

import { useState } from "react";
import { post, read, type Language } from "../lib/checkout";

type Ticket = { id: string; order_id: string | null; state: "OPEN" | "ASSIGNED" | "CLOSED"; response: string | null };

export function CustomerHandoff({
  language, getCsrfToken,
}: { language: Language; getCsrfToken: () => string }) {
  const [tickets, setTickets] = useState<Ticket[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const th = language === "th";
  const stages = th
    ? { OPEN: "รอพนักงานรับงาน", ASSIGNED: "พนักงานกำลังตรวจสอบ", CLOSED: "พนักงานตอบแล้ว" }
    : { OPEN: "Waiting for staff", ASSIGNED: "Staff are reviewing", CLOSED: "Staff replied" };

  async function load(request = false) {
    setBusy(true);
    setError("");
    try {
      if (request) await post("/handoff", {}, getCsrfToken());
      const result = await read<{ tickets: Ticket[] }>("/handoff");
      setTickets(result.tickets);
    } catch {
      setError(th ? "โหลดสถานะไม่ได้ กรุณาลองอีกครั้ง" : "Could not check the status. Please try again.");
    } finally {
      setBusy(false);
    }
  }

  return (
    <details className="mt-3" onToggle={(event) => {
      if (event.currentTarget.open) void load();
    }}>
      <summary>{th ? "ติดต่อพนักงาน" : "Contact staff"}</summary>
      <div className="grid gap-2 pt-2">
        {error && <p role="alert">{error}</p>}
        {busy && <p role="status">{th ? "กำลังตรวจสอบ" : "Checking"}</p>}
        <ul className="admin-entries">
          {tickets.slice(0, 3).map((ticket) => (
            <li key={ticket.id}>
              <p>{stages[ticket.state]}</p>
              {ticket.order_id && <p className="order-ref">{ticket.order_id}</p>}
              {ticket.response && <p>{ticket.response}</p>}
            </li>
          ))}
        </ul>
        {!tickets.some((ticket) => !ticket.order_id && ticket.state !== "CLOSED") && (
          <button type="button" className="outline-button" disabled={busy} onClick={() => void load(true)}>
            {th ? "ขอคุยกับพนักงาน" : "Request help"}
          </button>
        )}
        <button type="button" className="outline-button" disabled={busy} onClick={() => void load()}>
          {th ? "ตรวจคำตอบล่าสุด" : "Check for updates"}
        </button>
      </div>
    </details>
  );
}
