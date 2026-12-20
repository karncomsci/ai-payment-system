"use client";

import { useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { CustomerHandoff } from "./CustomerHandoff";
import {
  baht,
  type Cart,
  type ChatMessage,
  type Language,
  type Product,
  type Variant,
} from "../lib/checkout";

type CatalogEntry = { product: Product; variant: Variant };

const ASSISTANT_COLOR_WORDS = [
  "ดำ", "งาช้าง", "เขียวมอส", "กรมท่า", "เทาหิน", "อิฐ", "ไวน์",
  "black", "ivory", "moss", "navy", "slate", "clay", "wine",
];

function assistantClauseTokens(clause: string): string[] {
  const tokens: string[] = [];
  let remaining = clause;
  for (const color of ASSISTANT_COLOR_WORDS) {
    if (remaining.toLowerCase().includes(color.toLowerCase())) {
      remaining = remaining.replace(new RegExp(color, "gi"), " ");
      tokens.push(color);
    }
  }
  remaining = remaining.replace(/สี|ไซซ์/g, " ");
  for (const token of remaining.split(/\s+/)) {
    const trimmed = token.trim();
    if (trimmed && trimmed !== "และ" && trimmed !== "and" && trimmed !== ",") {
      tokens.push(trimmed);
    }
  }
  if (tokens.length === 0) tokens.push(clause.trim());
  return tokens;
}

function assistantClauseMatches(entry: CatalogEntry, clause: string): boolean {
  const cl = clause.trim().toLowerCase();
  if (!cl) return false;
  const fields = [
    entry.product.name,
    entry.product.name_en,
    entry.product.category,
    entry.variant.color_th,
    entry.variant.color_en,
    entry.variant.sku,
  ];
  const tokens = assistantClauseTokens(cl);
  return tokens.every((token) =>
    /^(xs|s|m|l|xl|xxl)$/.test(token)
      ? entry.variant.size.toLowerCase() === token
      : fields.some((field) => field.toLowerCase().includes(token)),
  );
}

function recommendCatalog(entries: CatalogEntry[], text: string): CatalogEntry[] {
  const q = text.trim().toLowerCase();
  if (!q) return [];

  // Budget detection (e.g., "งบ 300", "ไม่เกิน 350", "under 300")
  const budgetMatch = q.match(/(?:ไม่เกิน|งบ|under|below|max|<=?)\s*(\d{2,4})/);
  const maxBaht = budgetMatch ? Number(budgetMatch[1]) : null;

  // Occasion / outfit presets
  if (q.includes("ทำงาน") || q.includes("ออฟฟิศ") || q.includes("work") || q.includes("office")) {
    return entries
      .filter(({ product }) => product.name_en === "Oxford shirt" || product.name_en === "Straight-leg trousers")
      .slice(0, 4);
  }
  if (q.includes("ออกงาน") || q.includes("ทางการ") || q.includes("event") || q.includes("formal")) {
    return entries
      .filter(({ product }) => product.name_en === "Bomber jacket" || product.name_en === "Oxford shirt" || product.name_en === "Straight-leg trousers")
      .slice(0, 4);
  }
  if (q.includes("ลำลอง") || q.includes("ชิล") || q.includes("เที่ยว") || q.includes("casual")) {
    return entries
      .filter(({ product }) => product.name_en === "Crew-neck tee" || product.name_en === "Pullover hoodie" || product.name_en === "Tailored shorts")
      .slice(0, 4);
  }

  // Exact black-tee shortcut (keeps existing behavior for the featured product).
  if (q === "เสื้อดำ" || q === "black tee") {
    return entries.filter(({ variant }) => variant.sku === "tee-black-m").slice(0, 4);
  }

  let filtered = entries;
  if (maxBaht !== null && Number.isFinite(maxBaht)) {
    filtered = filtered.filter(({ variant }) => variant.price_minor <= maxBaht * 100);
    if (filtered.length > 0) {
      return [...filtered]
        .sort((a, b) => a.variant.price_minor - b.variant.price_minor)
        .slice(0, 4);
    }
  }

  // Split into OR clauses on conjunctions/punctuation, then match each clause.
  const clauses = q
    .replace(/และ/g, "\n")
    .replace(/\band\b/g, "\n")
    .split(/[\n,;、]+/)
    .map((s) => s.trim())
    .filter(Boolean);
  const effectiveClauses = clauses.length ? clauses : [q];

  const seen = new Set<string>();
  const matches: CatalogEntry[] = [];
  for (const clause of effectiveClauses) {
    for (const entry of entries) {
      if (seen.has(entry.variant.variant_id)) continue;
      if (assistantClauseMatches(entry, clause)) {
        seen.add(entry.variant.variant_id);
        matches.push(entry);
      }
    }
  }
  return matches.slice(0, 6);
}

function asksAboutCoupons(text: string): boolean {
  const q = text.toLowerCase();
  return (
    q.includes("ส่วนลด") ||
    q.includes("คูปอง") ||
    q.includes("โปร") ||
    q.includes("coupon") ||
    q.includes("discount") ||
    q.includes("promo")
  );
}

export function AssistantWidget({
  language,
  ready,
  sending,
  busy,
  products,
  cart,
  chat,
  chatDraft,
  isOpen,
  onToggle,
  onDraftChange,
  onSendText,
  onClearChat,
  onAddToCart,
  onFocusCatalogSearch,
  onSelectCoupon,
  getCsrfToken,
}: {
  language: Language;
  ready: boolean;
  sending: boolean;
  busy: boolean;
  products: Product[];
  cart?: Cart;
  chat: ChatMessage[];
  chatDraft: string;
  isOpen: boolean;
  onToggle: (next: boolean) => void;
  onDraftChange: (value: string) => void;
  onSendText: (text: string) => Promise<void>;
  onClearChat: () => Promise<void>;
  onAddToCart: (variantId: string, nextQty: number) => void;
  onFocusCatalogSearch: (query: string) => void;
  onSelectCoupon: (code: string) => void;
  getCsrfToken: () => string;
}) {
  const th = language === "th";
  const [lastQuery, setLastQuery] = useState("");
  const [clearing, setClearing] = useState(false);
  const logRef = useRef<HTMLDivElement>(null);

  const catalogEntries = useMemo<CatalogEntry[]>(
    () =>
      products.flatMap((product) =>
        product.variants.map((variant) => ({ product, variant })),
      ),
    [products],
  );

  const lastUserMessage = useMemo(() => {
    for (let i = chat.length - 1; i >= 0; i -= 1) {
      if (chat[i].role === "USER") return chat[i].text;
    }
    return lastQuery;
  }, [chat, lastQuery]);

  const recommendations = useMemo(
    () => recommendCatalog(catalogEntries, lastUserMessage),
    [catalogEntries, lastUserMessage],
  );

  const showCoupons = useMemo(
    () => asksAboutCoupons(lastUserMessage),
    [lastUserMessage],
  );

  useEffect(() => {
    if (isOpen && logRef.current) {
      logRef.current.scrollTop = logRef.current.scrollHeight;
    }
  }, [chat, recommendations, isOpen]);

  const quickPrompts = th
    ? [
        "แนะนำชุดทำงาน",
        "งบไม่เกิน 300 บาท",
        "เสื้อดำ",
        "มีโค้ดส่วนลดอะไรบ้าง",
        "ดูตะกร้า",
      ]
    : [
        "Workwear outfit",
        "Under 300 THB",
        "Black tee",
        "Available coupons",
        "Show my cart",
      ];

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const text = chatDraft.trim();
    if (!text || !ready || sending) return;
    setLastQuery(text);
    await onSendText(text);
  }

  async function handleQuickPrompt(promptText: string) {
    if (!ready || sending) return;
    setLastQuery(promptText);
    await onSendText(promptText);
  }

  async function handleClearChat() {
    if (!ready || sending || clearing) return;
    const ok = window.confirm(
      th ? "ล้างประวัติแชททั้งหมดและเริ่มสนทนาใหม่?" : "Clear all chat history and start a new conversation?",
    );
    if (!ok) return;
    setClearing(true);
    try {
      await onClearChat();
      setLastQuery("");
    } finally {
      setClearing(false);
    }
  }

  if (!isOpen) {
    return (
      <div
        style={{
          position: "fixed",
          right: "1rem",
          bottom: "var(--assistant-bottom, 1rem)",
          zIndex: 40,
        }}
      >
        <button
          type="button"
          className="primary-button"
          data-testid="chat-toggle"
          aria-expanded="false"
          aria-controls="assistant"
          onClick={() => onToggle(true)}
          style={{
            borderRadius: "999px",
            padding: "0.75rem 1.15rem",
            boxShadow: "0 10px 25px rgba(15, 23, 42, 0.25)",
            display: "flex",
            alignItems: "center",
            gap: "0.5rem",
          }}
        >
          <span aria-hidden="true">💬</span>
          <span>{th ? "ผู้ช่วย AI เลือกสินค้า" : "AI Shopping Assistant"}</span>
          {chat.length > 0 && (
            <span className="nav-count" style={{ marginLeft: "0.25rem" }}>
              {chat.length}
            </span>
          )}
        </button>
      </div>
    );
  }

  return (
    <section
      id="assistant"
      aria-labelledby="assistant-heading"
      data-testid="assistant-drawer"
      className="panel assistant"
      style={{
        position: "fixed",
        right: "0.75rem",
        bottom: "var(--assistant-bottom, 0.75rem)",
        zIndex: 40,
        width: "min(370px, calc(100vw - 1.5rem))",
        maxHeight: "min(72vh, 560px)",
        display: "flex",
        flexDirection: "column",
        backgroundColor: "#ffffff",
        borderRadius: "0.9rem",
        boxShadow: "0 18px 40px rgba(15, 23, 42, 0.22)",
        overflow: "hidden",
      }}
    >
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: "0.5rem",
          paddingBottom: "0.5rem",
          borderBottom: "1px solid rgba(15, 23, 42, 0.1)",
        }}
      >
        <div>
          <h2 id="assistant-heading" style={{ margin: 0, fontSize: "1rem" }}>
            {th ? "💬 ผู้ช่วย AI เลือกสินค้า" : "💬 AI Shopping Assistant"}
          </h2>
          <p className="muted-text" style={{ margin: 0, fontSize: "0.78rem" }}>
            {th
              ? "ช่วยค้นหา จัดชุด แนะนำตามงบ และเช็กโค้ดส่วนลด"
              : "Search items, outfit ideas, budget picks & coupons"}
          </p>
        </div>
        <div style={{ display: "flex", gap: "0.3rem", flexShrink: 0 }}>
          <button
            type="button"
            className="outline-button"
            data-testid="chat-clear"
            aria-label={th ? "ล้างแชทและเริ่มสนทนาใหม่" : "Clear chat and start a new conversation"}
            title={th ? "ล้างแชท / เริ่มสนทนาใหม่" : "Clear chat / new conversation"}
            disabled={!ready || sending || clearing || (chat.length === 0 && !chatDraft)}
            onClick={() => { void handleClearChat(); }}
            style={{ padding: "0.25rem 0.55rem", fontSize: "0.78rem" }}
          >
            {clearing ? "..." : th ? "ล้างแชท" : "Clear"}
          </button>
          <button
            type="button"
            className="outline-button"
            data-testid="chat-close"
            aria-label={th ? "ย่อหน้าต่างแชทผู้ช่วย AI" : "Minimize AI assistant"}
            onClick={() => onToggle(false)}
            style={{ padding: "0.25rem 0.6rem", minWidth: "2rem" }}
          >
            −
          </button>
        </div>
      </div>

      <div
        style={{
          display: "flex",
          flexWrap: "wrap",
          gap: "0.35rem",
          padding: "0.5rem 0",
        }}
      >
        {quickPrompts.map((promptText) => (
          <button
            key={promptText}
            type="button"
            className="outline-button"
            disabled={!ready || sending}
            onClick={() => { void handleQuickPrompt(promptText); }}
            style={{
              fontSize: "0.78rem",
              padding: "0.25rem 0.55rem",
              borderRadius: "999px",
            }}
          >
            {promptText}
          </button>
        ))}
      </div>

      <div
        ref={logRef}
        className="messages"
        role="log"
        aria-live="polite"
        style={{
          flex: 1,
          minHeight: "120px",
          maxHeight: "260px",
          overflowY: "auto",
          paddingRight: "0.25rem",
        }}
      >
        {chat.length === 0 && (
          <p className="assistant-message">
            {th
              ? "สวัสดีครับ! บอกงบประมาณ โอกาสใส่ (เช่น ชุดทำงาน/ออกงาน/ลำลอง) หรือสีที่ชอบได้เลย ผมช่วยคัดสินค้าและเพิ่มลงตะกร้าให้ครับ"
              : "Hi! Tell me your budget, occasion (workwear/event/casual), or preferred color and I will find matching pieces for you."}
          </p>
        )}
        {chat.map((message) => (
          <p
            className={message.role === "USER" ? "user-message" : "assistant-message"}
            key={message.message_id}
          >
            {message.text}
          </p>
        ))}

        {showCoupons && (
          <div
            data-testid="assistant-coupons"
            style={{
              marginTop: "0.5rem",
              padding: "0.6rem",
              borderRadius: "0.6rem",
              border: "1px solid rgba(15, 23, 42, 0.12)",
              backgroundColor: "#f8fafc",
            }}
          >
            <p style={{ margin: "0 0 0.4rem 0", fontSize: "0.82rem", fontWeight: 600 }}>
              {th ? "โค้ดส่วนลดที่ใช้ได้ตอนนี้:" : "Available discount codes:"}
            </p>
            <div style={{ display: "flex", flexWrap: "wrap", gap: "0.35rem" }}>
              {[
                { code: "SAVE50", label: th ? "SAVE50 (ลด ฿50)" : "SAVE50 (-฿50)" },
                { code: "WELCOME10", label: th ? "WELCOME10 (ลด 10%)" : "WELCOME10 (10% off)" },
                { code: "VIP20", label: th ? "VIP20 (ลด 20% 2+ ชิ้น)" : "VIP20 (20% off 2+)" },
              ].map((c) => (
                <button
                  key={c.code}
                  type="button"
                  className="outline-button"
                  onClick={() => onSelectCoupon(c.code)}
                  style={{ fontSize: "0.76rem", padding: "0.2rem 0.5rem" }}
                >
                  {c.label}
                </button>
              ))}
            </div>
          </div>
        )}

        {recommendations.length > 0 && (
          <div
            data-testid="assistant-recommendations"
            style={{
              marginTop: "0.5rem",
              display: "flex",
              flexDirection: "column",
              gap: "0.4rem",
            }}
          >
            <p className="muted-text" style={{ margin: 0, fontSize: "0.78rem" }}>
              {th ? "สินค้าที่ตรงกับคำขอของคุณ:" : "Matching items in stock:"}
            </p>
            {recommendations.map(({ product, variant }) => {
              const name = th ? product.name : product.name_en;
              const color = th ? variant.color_th : variant.color_en;
              const currentQty =
                cart?.items.find((i) => i.variant_id === variant.variant_id)?.quantity ?? 0;
              return (
                <div
                  key={variant.variant_id}
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: "0.5rem",
                    padding: "0.45rem 0.6rem",
                    borderRadius: "0.5rem",
                    border: "1px solid rgba(15, 23, 42, 0.12)",
                    backgroundColor: "#f8fafc",
                    fontSize: "0.82rem",
                  }}
                >
                  <div style={{ minWidth: 0 }}>
                    <strong style={{ display: "block" }}>{name}</strong>
                    <span className="muted-text">
                      {color} · {variant.size} · {baht(variant.price_minor, language)}
                    </span>
                  </div>
                  <div style={{ display: "flex", gap: "0.3rem", flexShrink: 0 }}>
                    <button
                      type="button"
                      className="outline-button"
                      style={{ fontSize: "0.75rem", padding: "0.2rem 0.45rem" }}
                      onClick={() => onFocusCatalogSearch(name)}
                    >
                      {th ? "ดู" : "View"}
                    </button>
                    <button
                      type="button"
                      className="primary-button"
                      disabled={busy || currentQty >= variant.available}
                      style={{ fontSize: "0.75rem", padding: "0.2rem 0.5rem" }}
                      onClick={() => onAddToCart(variant.variant_id, currentQty + 1)}
                    >
                      {th ? "+ ตะกร้า" : "+ Cart"}
                    </button>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </div>

      <form
        onSubmit={(event) => { void handleSubmit(event); }}
        className="chat-form"
        style={{ marginTop: "0.5rem" }}
      >
        <input
          data-testid="chat-input"
          aria-label={th ? "ถามเรื่องสินค้า งบประมาณ หรือจัดชุด" : "Ask about items, budget, or outfits"}
          placeholder={th ? "เช่น แนะนำชุดทำงาน, งบไม่เกิน 300..." : "e.g. Workwear, under 300 THB..."}
          maxLength={2000}
          value={chatDraft}
          onChange={(event) => onDraftChange(event.target.value)}
        />
        <button
          className="primary-button"
          data-testid="chat-send"
          type="submit"
          disabled={!ready || sending || !chatDraft.trim()}
        >
          {th ? "ส่ง" : "Send"}
        </button>
      </form>
      {ready && <CustomerHandoff language={language} getCsrfToken={getCsrfToken} />}
    </section>
  );
}
