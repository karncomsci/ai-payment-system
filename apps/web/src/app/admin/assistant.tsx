"use client";

import { FormEvent, useEffect, useState } from "react";

const providers = {
  claude_code: {
    name: "Claude Code",
    authUrl: "https://claude.ai/login",
    models: [
      { value: "sonnet", label: "Claude Sonnet (แนะนำ)" },
      { value: "opus", label: "Claude Opus" },
      { value: "haiku", label: "Claude Haiku" },
    ],
  },
  codex: {
    name: "Codex",
    authUrl: "https://chatgpt.com/auth/login",
    models: [
      { value: "default", label: "โมเดลเริ่มต้นของบัญชี (แนะนำ)" },
      { value: "gpt-6.3-astra", label: "GPT-6.3 Astra" },
    ],
  },
  google_antigravity: {
    name: "Google Antigravity",
    authUrl: "https://antigravity.google/",
    models: [
      { value: "gemini-2.5-pro", label: "Gemini 2.5 Pro (แนะนำ)" },
      { value: "gemini-2.5-flash", label: "Gemini 2.5 Flash" },
      { value: "gemini-2.0-flash", label: "Gemini 2.0 Flash" },
    ],
  },
} as const;
type Provider = keyof typeof providers;
type ProviderModels = Record<Provider, string>;
type Settings = {
  version: number;
  provider_order: Provider[];
  automatic_fallback: boolean;
  provider_models: ProviderModels;
  codex_available?: boolean;
};
const path = "/api/v1/admin/assistant";
const connectingStorageKey = "saidee:admin-assistant-connecting";
const providerIds = Object.keys(providers) as Provider[];
const unverifiedReasons: Partial<Record<Provider, string>> = {
  claude_code: "ปิดการใช้บัญชี Claude Code Subscription ตอบลูกค้าอัตโนมัติตามข้อกำหนดผู้ให้บริการ ใช้ได้เฉพาะงานพัฒนา",
  google_antigravity: "ยังไม่ผ่านการตรวจสิทธิ์และการรองรับเรียกอัตโนมัติจากเซิร์ฟเวอร์สำหรับตอบลูกค้า",
};

function defaultModels(): ProviderModels {
  return {
    claude_code: "sonnet",
    codex: "default",
    google_antigravity: "gemini-2.5-pro",
  };
}

function readConnecting(): Provider[] {
  try {
    const parsed: unknown = JSON.parse(window.localStorage.getItem(connectingStorageKey) ?? "[]");
    if (!Array.isArray(parsed)) return [];
    return providerIds.filter((id) => parsed.includes(id));
  } catch {
    return [];
  }
}

function writeConnecting(ids: Provider[]) {
  try {
    window.localStorage.setItem(connectingStorageKey, JSON.stringify(ids));
  } catch {
    // The indicator still works for the current page when storage is unavailable.
  }
}

export function clearAssistantConnectingStorage() {
  try {
    window.localStorage.removeItem(connectingStorageKey);
  } catch {
    // Ignore when storage is unavailable.
  }
}

export function AdminAssistant({
  csrf,
  onUnauthorized,
}: {
  csrf: string;
  onUnauthorized: () => void;
}) {
  const [settings, setSettings] = useState<Settings | null>(null);
  const [connecting, setConnecting] = useState<Provider[]>([]);
  const [status, setStatus] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    const controller = new AbortController();
    const timer = window.setTimeout(() => setConnecting(readConnecting()), 0);
    async function load() {
      try {
        const response = await fetch(path, { signal: controller.signal });
        if (response.status === 401) {
          setSettings(null);
          onUnauthorized();
          return;
        }
        if (!response.ok) throw new Error();
        const data = await response.json() as Settings;
        setSettings({ ...data, provider_models: { ...defaultModels(), ...data.provider_models } });
      } catch {
        if (!controller.signal.aborted) setStatus("โหลดการตั้งค่าไม่ได้");
      }
    }
    void load();
    return () => {
      window.clearTimeout(timer);
      controller.abort();
    };
  }, [onUnauthorized]);

  function chooseActive(selected: Provider) {
    setSettings((current) => {
      if (!current) return current;
      return {
        ...current,
        provider_order: [selected, ...current.provider_order.filter((id) => id !== selected)],
      };
    });
  }

  function chooseModel(provider: Provider, model: string) {
    setSettings((current) => current ? {
      ...current,
      provider_models: { ...current.provider_models, [provider]: model },
    } : current);
  }

  function startConnecting(provider: Provider) {
    setConnecting((current) => {
      if (current.includes(provider)) return current;
      const next = [...current, provider];
      writeConnecting(next);
      return next;
    });
  }

  function stopConnecting(provider: Provider) {
    setConnecting((current) => {
      const next = current.filter((id) => id !== provider);
      writeConnecting(next);
      return next;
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
        body: JSON.stringify({
          version: settings.version,
          provider_order: settings.provider_order,
          automatic_fallback: settings.automatic_fallback,
          provider_models: settings.provider_models,
        }),
      });
      if (response.status === 401) {
        setSettings(null);
        onUnauthorized();
        return;
      }
      if (response.ok) {
        setSettings(await response.json());
        setStatus("บันทึกการตั้งค่าแล้ว");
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
      <p id="subscription-status">
        เลือกผู้ช่วยหลักได้ครั้งละหนึ่งเจ้า เลือกโมเดล และกดเชื่อมต่อเพื่อเปิดหน้าลงชื่อเข้าใช้ทางการของผู้ให้บริการ
        ระบบจะยืนยันสิทธิ์ตอบลูกค้าอัตโนมัติก่อนเปิดใช้งานจริง
      </p>
      {status && <p role="status">{status}</p>}
      {settings && (
        <form className="address-form assistant-form" onSubmit={save}>
          <div className="assistant-providers">
            {providerIds.map((id) => {
              const provider = providers[id];
              const active = settings.provider_order[0] === id;
              const isConnecting = connecting.includes(id);
              const available = id === "codex" && settings.codex_available === true;
              const verifiedOnly = settings.codex_available === true;
              const connected = isConnecting || available;
              const reason = available ? null : unverifiedReasons[id] ?? "ยังไม่ได้เปิดใช้งาน หรือยังไม่ยืนยันบัญชี ChatGPT และสิทธิ์ตอบลูกค้าอัตโนมัติ";
              return (
                <article className={`provider-card${active ? " selected" : ""}`} key={id}>
                  <div className="provider-head">
                    <div className="provider-title">
                      <span
                        className={`status-dot${connected ? " connecting" : ""}`}
                        data-testid={`provider-dot-${id}`}
                        aria-hidden="true"
                      />
                      <h3>{provider.name}</h3>
                    </div>
                    <span
                      className={`provider-status${connected ? " connecting" : ""}`}
                      data-testid={`provider-status-${id}`}
                      aria-live="polite"
                    >
                      {available ? "เชื่อมต่อแล้ว (บัญชี ChatGPT)"
                        : isConnecting ? "กำลังเชื่อมต่อ"
                        : unverifiedReasons[id] ? "UNVERIFIED" : "ยังไม่เชื่อมต่อ"}
                    </span>
                  </div>
                  <label className="provider-radio">
                    <input
                      type="radio"
                      name="active-provider"
                      value={id}
                      checked={active}
                      disabled={verifiedOnly && !available}
                      onChange={() => chooseActive(id)}
                    />
                    ใช้ {provider.name} เป็นผู้ช่วยหลัก
                  </label>
                  {reason && <p className="provider-reason">{reason}</p>}
                  <label>โมเดล {provider.name}
                    <select
                      className="admin-select"
                      value={settings.provider_models[id]}
                      onChange={(event) => chooseModel(id, event.target.value)}
                    >
                      {provider.models.map((model) => (
                        <option key={model.value} value={model.value}>{model.label}</option>
                      ))}
                    </select>
                  </label>
                  <div className="provider-actions">
                    <a
                      className="outline-button provider-connect"
                      href={provider.authUrl}
                      target="_blank"
                      rel="noopener noreferrer"
                      aria-describedby="subscription-status"
                      onClick={() => startConnecting(id)}
                    >
                      เชื่อมต่อ {provider.name}
                    </a>
                    {isConnecting && (
                      <button
                        type="button"
                        className="outline-button"
                        onClick={() => stopConnecting(id)}
                      >
                        ยกเลิกการเชื่อมต่อ
                      </button>
                    )}
                  </div>
                </article>
              );
            })}
          </div>
          <label className="admin-checkbox">
            <input type="checkbox" checked={settings.automatic_fallback}
              onChange={(event) => setSettings({ ...settings, automatic_fallback: event.target.checked })} />
            สลับอัตโนมัติเมื่อใช้ตัวหลักไม่ได้
          </label>
          <button type="submit" className="primary-button" disabled={busy}>บันทึกการตั้งค่า</button>
        </form>
      )}
    </section>
  );
}
