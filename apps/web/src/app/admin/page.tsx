"use client";

import { FormEvent, useCallback, useEffect, useState } from "react";
import { AdminCatalog } from "./catalog";
import { AdminAssistant, clearAssistantConnectingStorage } from "./assistant";
import { AdminHandoff, AdminOrders } from "./queues";

type Session = {
  handle: string;
  role: "OWNER" | "CATALOG" | "OPERATIONS" | "SUPPORT";
  csrf_token: string;
};

type AuditEntry = {
  correlation_id: string;
  actor_handle: string;
  actor_role: string;
  action: string;
  target_ref: string;
  created_at: string;
};

const ADMIN_API = "/api/v1/admin";
const dateTime = new Intl.DateTimeFormat("th-TH", {
  dateStyle: "short", timeStyle: "medium", timeZone: "Asia/Bangkok",
});

export default function AdminPage() {
  const [session, setSession] = useState<Session | null>(null);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState("");
  const [entries, setEntries] = useState<AuditEntry[] | null>(null);
  const [section, setSection] = useState<"catalog" | "orders" | "handoff" | "assistant" | "audit" | null>(null);

  const clearSession = useCallback((expired: boolean) => {
    clearAssistantConnectingStorage();
    setSession(null);
    setEntries(null);
    setSection(null);
    if (expired) {
      setNotice("เซสชันหมดอายุ กรุณาเข้าสู่ระบบอีกครั้ง");
    }
  }, []);

  const handleUnauthorized = useCallback(() => {
    clearSession(true);
  }, [clearSession]);


  useEffect(() => {
    const request = new AbortController();
    async function restoreSession() {
      try {
        const response = await fetch(`${ADMIN_API}/session`, { signal: request.signal });
        if (response.ok) setSession(await response.json());
        else if (response.status !== 401) setNotice("ตรวจสอบเซสชันไม่ได้ กรุณาลองอีกครั้ง");
      } catch {
        if (!request.signal.aborted) setNotice("เชื่อมต่อระบบจัดการร้านไม่ได้");
      } finally {
        if (!request.signal.aborted) setLoading(false);
      }
    }
    void restoreSession();
    return () => request.abort();
  }, []);

  async function login(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const form = event.currentTarget;
    const fields = new FormData(form);
    form.reset();
    setBusy(true);
    setNotice("");
    try {
      const response = await fetch(`${ADMIN_API}/login`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ handle: fields.get("handle"), credential: fields.get("credential") }),
      });
      if (response.ok) setSession(await response.json());
      else if (response.status === 401) setNotice("ชื่อบัญชีหรือรหัสผ่านไม่ถูกต้อง");
      else if (response.status === 429) setNotice("มีการลองเข้าระบบหลายครั้ง กรุณารอแล้วลองใหม่");
      else setNotice("เข้าระบบไม่ได้ กรุณาลองอีกครั้ง");
    } catch {
      setNotice("เชื่อมต่อระบบจัดการร้านไม่ได้");
    } finally {
      setBusy(false);
    }
  }

  async function sessionRequest(path: string, method = "GET") {
    if (!session) return;
    setBusy(true);
    setNotice("");
    try {
      const response = await fetch(`${ADMIN_API}${path}`, {
        method,
        headers: method === "GET" ? {} : { "X-CSRF-Token": session.csrf_token },
      });
      if (response.status === 401) {
        clearSession(true);
      } else if (response.ok && method === "DELETE") {
        clearSession(false);
      } else if (response.ok) {
        const result: { entries: AuditEntry[] } = await response.json();
        setEntries(result.entries);
      } else {
        setNotice("ดำเนินการไม่ได้ กรุณาลองอีกครั้ง");
      }
    } catch {
      setNotice("เชื่อมต่อระบบจัดการร้านไม่ได้");
    } finally {
      setBusy(false);
    }
  }

  return (
    <main lang="th" className={session ? "admin-page admin-workspace" : "checkout-page admin-page"}>
      <section className="panel checkout-panel">
        <h1>จัดการร้าน Saidee Store</h1>
        {notice && <p className="shop-error" role="alert">{notice}</p>}
        {loading ? <p role="status">กำลังตรวจสอบเซสชัน</p> : session ? (
          <>
            <p>บัญชี {session.handle} · สิทธิ์ {session.role}</p>
            <nav aria-label="เมนูจัดการร้าน" className="admin-menu">
              {(session.role === "OWNER" || session.role === "CATALOG") && (
                <button className="outline-button" aria-pressed={section === "catalog"}
                  onClick={() => setSection("catalog")}>สินค้า สต็อก และราคา</button>
              )}
              {(session.role === "OWNER" || session.role === "OPERATIONS") && (
                <button className="outline-button" aria-pressed={section === "orders"}
                  onClick={() => setSection("orders")}>คำสั่งซื้อและการกระทบยอด</button>
              )}
              {(session.role === "OWNER" || session.role === "SUPPORT") && (
                <button className="outline-button" aria-pressed={section === "handoff"}
                  onClick={() => setSection("handoff")}>คิวส่งต่อพนักงาน</button>
              )}
              {session.role === "OWNER" && (
                <>
                  <button className="outline-button" aria-pressed={section === "assistant"}
                    onClick={() => setSection("assistant")}>ตั้งค่าผู้ช่วย AI</button>
                  <button className="outline-button" aria-pressed={section === "audit"} disabled={busy}
                    onClick={() => { setSection("audit"); void sessionRequest("/audit"); }}>ประวัติการทำงาน</button>
                </>
              )}
            </nav>
            <button className="outline-button" disabled={busy} onClick={() => void sessionRequest("/session", "DELETE")}>
              ออกจากระบบ
            </button>
          </>
        ) : (
          <>
            <form className="address-form" onSubmit={login}>
              <label>ชื่อบัญชี
                <input name="handle" autoComplete="username" autoCapitalize="none" required maxLength={50} />
              </label>
              <label>รหัสผ่าน
                <input name="credential" type="password" autoComplete="current-password" required maxLength={128} />
              </label>
              <button type="submit" className="primary-button" disabled={busy}>เข้าสู่ระบบ</button>
            </form>
          </>
        )}
      </section>
      {session && section === "catalog" && (
        <AdminCatalog csrf={session.csrf_token} onUnauthorized={handleUnauthorized} />
      )}
      {session && section === "orders" && (
        <AdminOrders csrf={session.csrf_token} onUnauthorized={handleUnauthorized} />
      )}
      {session && section === "handoff" && (
        <AdminHandoff csrf={session.csrf_token} onUnauthorized={handleUnauthorized} />
      )}
      {session && section === "assistant" && (
        <AdminAssistant csrf={session.csrf_token} onUnauthorized={handleUnauthorized} />
      )}
      {session && section === "audit" && (
        <section className="panel admin-content">
          <h2>ประวัติการทำงาน</h2>
          {busy && <p role="status">กำลังโหลดประวัติ</p>}
          {entries?.length === 0 && <p>ยังไม่มีรายการ</p>}
          <ul className="admin-entries">
            {entries?.map((entry) => (
              <li className="order-ref" key={entry.correlation_id}>
                <time dateTime={entry.created_at}>{dateTime.format(new Date(entry.created_at))}</time>
                {" · "}{entry.actor_handle} ({entry.actor_role}) · {entry.action}
                <br />{entry.target_ref}
                <br />รหัสอ้างอิง {entry.correlation_id}
              </li>
            ))}
          </ul>
        </section>
      )}
    </main>
  );
}
