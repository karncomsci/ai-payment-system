"use client";

import { FormEvent, useEffect, useState } from "react";

const providers = {
  claude_code: "Claude Code",
  codex: "Codex",
  google_antigravity: "Google Antigravity",
};
type Provider = keyof typeof providers;
type Settings = { version: number; provider_order: Provider[]; automatic_fallback: boolean };
const path = "/api/v1/admin/assistant";
const ranks = ["ตัวหลัก", "ตัวสำรองลำดับ 1", "ตัวสำรองลำดับ 2"];

export function AdminAssistant({ csrf }: { csrf: string }) {
  const [settings, setSettings] = useState<Settings | null>(null);
  const [status, setStatus] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    const controller = new AbortController();
    async function load() {
      try {
        const response = await fetch(path, { signal: controller.signal });
        if (!response.ok) throw new Error();
        setSettings(await response.json());
      } catch {
        if (!controller.signal.aborted) setStatus("โหลดการตั้งค่าไม่ได้");
      }
    }
    void load();
    return () => controller.abort();
  }, []);

  function choose(index: number, selected: Provider) {
    setSettings((current) => {
      if (!current) return current;
      const order = [...current.provider_order];
      const previous = order.indexOf(selected);
      [order[previous], order[index]] = [order[index], order[previous]];
      return { ...current, provider_order: order };
    });
  }

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!settings) return;
    setBusy(true);
    try {
      const response = await fetch(path, {
        method: "PUT",
        headers: { "Content-Type": "application/json", "X-CSRF-Token": csrf },
        body: JSON.stringify(settings),
      });
      if (response.ok) {
        setSettings(await response.json());
        setStatus("บันทึกการตั้งค่าจำลองแล้ว");
      } else if (response.status === 409) {
        setStatus("การตั้งค่าถูกเปลี่ยน กรุณาเปิดเมนูนี้ใหม่ก่อนแก้ไข");
      } else {
        setStatus("บันทึกการตั้งค่าไม่ได้");
      }
    } catch {
      setStatus("เชื่อมต่อระบบจัดการร้านไม่ได้");
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="panel admin-content">
      <h2>ตั้งค่าผู้ช่วย AI</h2>
      <h3>บัญชี Subscription</h3>
      <p id="subscription-status">รอยืนยันสิทธิ์จากผู้ให้บริการสำหรับการตอบลูกค้าอัตโนมัติ</p>
      <ul className="admin-entries">
        {Object.entries(providers).map(([id, name]) => (
          <li key={id}>
            <p>{name} · ยังไม่เชื่อมต่อ</p>
            <button type="button" className="outline-button" aria-describedby="subscription-status" disabled>
              เชื่อมบัญชี {name}
            </button>
          </li>
        ))}
      </ul>
      <h3>ลำดับผู้ช่วยในโหมดจำลอง</h3>
      {status && <p role="status">{status}</p>}
      {settings && (
        <form className="address-form" onSubmit={save}>
          {settings.provider_order.map((provider, index) => (
            <label key={ranks[index]}>{ranks[index]}
              <select className="admin-select" value={provider} onChange={(event) => choose(index, event.target.value as Provider)}>
                {Object.entries(providers).map(([id, name]) => <option key={id} value={id}>{name}</option>)}
              </select>
            </label>
          ))}
          <label className="admin-checkbox">
            <input type="checkbox" checked={settings.automatic_fallback}
              onChange={(event) => setSettings({ ...settings, automatic_fallback: event.target.checked })} />
            สลับอัตโนมัติเมื่อใช้ตัวหลักไม่ได้
          </label>
          <button type="submit" className="primary-button" disabled={busy}>บันทึกลำดับผู้ช่วย</button>
        </form>
      )}
    </section>
  );
}
