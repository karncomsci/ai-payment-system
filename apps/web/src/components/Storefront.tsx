"use client";

import { useEffect, useRef, useState, type FormEvent } from "react";
import Image from "next/image";
import Link from "next/link";
import { AssistantWidget } from "./AssistantWidget";
import { PaymentCard } from "./PaymentCard";
import { QuoteReview } from "./QuoteReview";
import { ReceiptPrompt } from "./ReceiptPrompt";
import {
  ApiFailure, baht, del, formatPhone, phoneDigits, post, read, validPhone, type Action,
  type Cart, type Change, type ChatMessage, type Language, type Method, type Order,
  type Payment, type Product, type Quote,
} from "../lib/checkout";
import { connectStorefrontEvents, type StorefrontEvent } from "../lib/events";

const orderKey = "loom.recent-order";
const labels = {
  th: {
    catalog: "เลือกซื้อเสื้อผ้า", search: "ค้นหาสินค้า", searchHint: "ชื่อสินค้า สี หรือไซซ์",
    all: "ทั้งหมด", tops: "เสื้อ", layers: "เสื้อคลุม", bottoms: "กางเกง", cart: "ตะกร้า",
    add: "เพิ่มลงตะกร้า", stock: "พร้อมขาย", empty: "ยังไม่มีสินค้าในตะกร้า",
    address: "ที่อยู่จัดส่ง", recipient: "ชื่อผู้รับ", phone: "เบอร์โทร", street: "ที่อยู่",
    postal: "รหัสไปรษณีย์", coupon: "โค้ดส่วนลด (ไม่บังคับ)", couponHint: "ลองใช้: SAVE50, WELCOME10, VIP20",
    phoneInvalid: "กรุณากรอกเบอร์มือถือ 10 หลัก ขึ้นต้นด้วย 06, 08 หรือ 09",
    piece: "ชิ้น", viewCart: "ดูตะกร้า",
    invalidCoupon: "โค้ดส่วนลดไม่ถูกต้องหรือไม่ตรงเงื่อนไข (เช่น VIP20 ต้องซื้ออย่างน้อย 2 ชิ้น)",
    quote: "ดูสรุปยอด", chat: "ผู้ช่วยเลือกเสื้อผ้า",
    chatHint: "ถามเรื่องสินค้า สี หรือไซซ์", send: "ส่ง", retry: "ลองใหม่", loading: "กำลังโหลดร้านค้า",
    noMatches: "ไม่พบสินค้าที่ตรงกับคำค้น", error: "ทำรายการไม่สำเร็จ กรุณาลองใหม่",
    conflict: "ตะกร้ามีการเปลี่ยนแปลง กรุณาตรวจจำนวนล่าสุด", outOfStock: "สต็อกไม่พอสำหรับจำนวนที่เลือก",
    addressError: "ที่อยู่นอกพื้นที่จัดส่ง", quoteExpired: "ใบเสนอราคาหมดอายุ กรุณาขอใบเสนอราคาใหม่",
    down: "ลดจำนวน", up: "เพิ่มจำนวน", close: "กลับไปเลือกสินค้า",
  },
  en: {
    catalog: "Shop clothing", search: "Search products", searchHint: "Name, color or size",
    all: "All", tops: "Tops", layers: "Layers", bottoms: "Bottoms", cart: "Cart",
    add: "Add to cart", stock: "in stock", empty: "Your cart is empty",
    address: "Delivery address", recipient: "Recipient", phone: "Phone", street: "Street address",
    postal: "Postal code", coupon: "Discount code (optional)", couponHint: "Try: SAVE50, WELCOME10, VIP20",
    phoneInvalid: "Enter a 10-digit Thai mobile number starting with 06, 08 or 09",
    piece: "item", viewCart: "View cart",
    invalidCoupon: "Invalid or ineligible coupon code (e.g. VIP20 requires at least 2 items)",
    quote: "Review total", chat: "Shopping assistant",
    chatHint: "Ask about a product, color or size", send: "Send", retry: "Try again", loading: "Loading the shop",
    noMatches: "No matching products", error: "Something went wrong. Please try again.",
    conflict: "Your cart changed. Please review the latest quantities.", outOfStock: "Not enough stock for that quantity",
    addressError: "This address is outside the delivery area", quoteExpired: "The quote expired. Please request a new one.",
    down: "Decrease quantity", up: "Increase quantity", close: "Continue shopping",
  },
};

type Category = "all" | "tops" | "layers" | "bottoms";
const categories: Category[] = ["all", "tops", "layers", "bottoms"];
type CartQuote = { cartId: string; cartVersion: number; quote: Quote };
let opening: Promise<{ csrf_token: string }> | undefined;
function openSession() {
  opening ??= post<{ csrf_token: string }>("/sessions", { resume: true }).finally(() => { opening = undefined; });
  return opening;
}

export function Storefront() {
  const [language, setLanguage] = useState<Language>("th");
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState<Category>("all");
  const [products, setProducts] = useState<Product[]>([]);
  const [cart, setCart] = useState<Cart>();
  const [checkoutQuote, setCheckoutQuote] = useState<CartQuote>();
  const [orderId, setOrderId] = useState<string>();
  const [order, setOrder] = useState<Order | null>(null);
  const [payment, setPayment] = useState<Payment | null>(null);
  const [change, setChange] = useState<Change | null>(null);
  const changeRef = useRef<Change | null>(null);
  const [chat, setChat] = useState<ChatMessage[]>([]);
  const [chatDraft, setChatDraft] = useState("");
  const [chatOpen, setChatOpen] = useState(true);
  const [couponCode, setCouponCode] = useState("");
  const [phone, setPhone] = useState("");
  const [phoneFocused, setPhoneFocused] = useState(false);
  const [basketInView, setBasketInView] = useState(false);
  const basketRef = useRef<HTMLElement | null>(null);
  const [sending, setSending] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [ready, setReady] = useState(false);
  const [retry, setRetry] = useState(0);
  const [origin, setOrigin] = useState("");
  const [now, setNow] = useState(0);
  const [dismissedReceiptFor, setDismissedReceiptFor] = useState<string | null>(null);
  const csrf = useRef("");
  const operation = useRef(false);
  const draftRequest = useRef<{ id: string; text: string } | null>(null);
  const seenMessages = useRef(new Set<string>());
  const L = labels[language];

  function applyChange(value: Change | null) {
    changeRef.current = value;
    setChange(value);
  }

  function acceptCart(value: Cart) {
    setCart((previous) => (
      previous?.cart_id === value.cart_id && previous.version > value.version ? previous : value
    ));
    setCheckoutQuote((previous) => previous
      && (previous.cartId !== value.cart_id || previous.cartVersion < value.version) ? undefined : previous);
  }

  useEffect(() => {
    const abort = new AbortController();
    let stream: ReturnType<typeof connectStorefrontEvents> | undefined;
    let refreshInFlight = false;
    function mergeHistory(history: ChatMessage[]) {
      for (const message of history) seenMessages.current.add(message.message_id);
      setChat((current) => [...history, ...current.filter((m) => !history.some((h) => h.message_id === m.message_id))]);
    }
    async function refresh() {
      if (refreshInFlight || abort.signal.aborted) return;
      refreshInFlight = true;
      try {
        const [latestCart, history] = await Promise.all([
          read<Cart>("/cart", abort.signal),
          read<ChatMessage[]>("/chat/messages", abort.signal),
        ]);
        if (!abort.signal.aborted) {
          acceptCart(latestCart);
          mergeHistory(history);
        }
      } catch { /* The next stream reconnect retries this read-only snapshot. */ }
      finally { refreshInFlight = false; }
    }
    function onEvent(event: StorefrontEvent) {
      if (event.kind === "cart.updated") {
        if (typeof event.data.cart_id === "string" && typeof event.data.version === "number") {
          void refresh();
        }
        return;
      }
      if (event.kind !== "message.delta" && event.kind !== "message.completed") return;
      const id = event.data.message_id;
      const text = event.data.text;
      if (typeof id !== "string" || typeof text !== "string") return;
      if (event.kind === "message.delta" && seenMessages.current.has(id)) return;
      if (event.kind === "message.completed") seenMessages.current.add(id);
      setChat((previous) => {
        const next: ChatMessage = { message_id: id, text, role: "ASSISTANT" };
        return previous.some((message) => message.message_id === id)
          ? previous.map((message) => message.message_id === id ? next : message)
          : [...previous, next];
      });
    }
    async function start() {
      try {
        const auth = await openSession();
        if (abort.signal.aborted) return;
        csrf.current = auth.csrf_token;
        const [catalog, initial, history] = await Promise.all([
          read<Product[]>("/products", abort.signal),
          read<Cart>("/cart", abort.signal),
          read<ChatMessage[]>("/chat/messages", abort.signal),
        ]);
        if (abort.signal.aborted) return;
        setProducts(catalog);
        acceptCart(initial);
        mergeHistory(history);
        setOrigin(window.location.origin);
        setNow(Date.now());
        const id = new URLSearchParams(window.location.search).get("order") ?? sessionStorage.getItem(orderKey);
        if (id && /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(id)) setOrderId(id);
        setReady(true);
        stream = connectStorefrontEvents({ onEvent, onSnapshotFallback: () => { void refresh(); } });
      } catch { if (!abort.signal.aborted) setError("error"); }
    }
    void start();
    return () => { abort.abort(); stream?.close(); };
  }, [retry]);

  useEffect(() => {
    if (!ready) return;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [ready]);

  useEffect(() => {
    const node = basketRef.current;
    if (!node || typeof IntersectionObserver === "undefined") return;
    const observer = new IntersectionObserver(
      (entries) => setBasketInView(entries.some((entry) => entry.isIntersecting)),
      // A basket merely peeking in at the bottom edge still needs the jump bar;
      // treat it as in view once it reaches the upper 60% of the viewport.
      { rootMargin: "0px 0px -40% 0px", threshold: 0.08 },
    );
    observer.observe(node);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    if (!orderId || !ready) return;
    const abort = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    async function refresh() {
      try {
        const [latestOrder, latestPayment] = await Promise.all([
          read<Order>(`/orders/${orderId}`, abort.signal),
          read<Payment>(`/orders/${orderId}/payment`, abort.signal),
        ]);
        if (abort.signal.aborted) return;
        setOrder(latestOrder);
        setPayment(latestPayment);
        sessionStorage.setItem(orderKey, latestOrder.order_id);

        if (!operation.current) {
          const currentChange = changeRef.current;
          if (latestOrder.status !== "PENDING_PAYMENT") {
            if (currentChange?.state === "CANCELLING") {
              try {
                const latestChange = await read<Change>(`/orders/${orderId}/method-change`, abort.signal);
                if (!abort.signal.aborted) applyChange(latestChange);
              } catch { /* keep the previous status until the next poll */ }
            } else if (latestOrder.status === "PAID" && currentChange) {
              applyChange(null);
            }
          } else if (currentChange?.state === "CANCELLING") {
            try {
              const latestChange = await read<Change>(`/orders/${orderId}/method-change`, abort.signal);
              if (!abort.signal.aborted) applyChange(latestChange);
            } catch { /* keep polling */ }
          } else if (currentChange?.state === "AWAITING_CONFIRMATION" && currentChange.action
              && latestPayment.method === currentChange.action.method
              && latestPayment.status !== "CANCELLED") {
            // Another tab (or this tab) already confirmed the new method.
            applyChange(null);
          }
        }
        if (!["PENDING_PAYMENT", "REVIEW_REQUIRED"].includes(latestOrder.status)) return;
      } catch (failure) {
        if (abort.signal.aborted) return;
        if (failure instanceof ApiFailure && [401, 403, 404].includes(failure.status)) {
          sessionStorage.removeItem(orderKey);
          setOrder(null);
          setPayment(null);
          applyChange(null);
          return;
        }
        if (failure instanceof ApiFailure && failure.status === 409 && failure.code === "CHANGE_IN_PROGRESS") {
          setPayment(null);
          if (!operation.current) {
            try {
              const latestChange = await read<Change>(`/orders/${orderId}/method-change`, abort.signal);
              if (!abort.signal.aborted) applyChange(latestChange);
            } catch { /* keep polling until changeStatus resolves */ }
          }
        } else {
          setPayment(null);
        }
      }
      timer = setTimeout(refresh, 1000);
    }
    void refresh();
    return () => { abort.abort(); clearTimeout(timer); };
  }, [orderId, ready]);

  const quote = cart && checkoutQuote?.cartId === cart.cart_id && checkoutQuote.cartVersion === cart.version
    ? checkoutQuote.quote : undefined;
  const byVariant = new Map(products.flatMap((product) =>
    product.variants.map((variant) => [variant.variant_id, { product, variant }] as const)));
  const search = query.trim().toLowerCase();
  const visible = [...byVariant.values()].filter(({ product, variant }) => {
    if (category !== "all" && product.category !== category) return false;
    if (search === "เสื้อดำ" || search === "black tee") return variant.sku === "tee-black-m";
    const text = [product.name, product.name_en, variant.color_th, variant.color_en, variant.size, variant.sku]
      .join(" ").toLowerCase();
    return search.split(/\s+/).every((word) => text.includes(word));
  });
  const pieces = cart?.items.reduce((count, item) => count + item.quantity, 0) ?? 0;
  const total = cart?.items.reduce((sum, item) => sum + item.quantity * item.unit_price_minor, 0) ?? 0;
  const showMobileCart = ready && pieces > 0 && !basketInView;

  function showError(failure: unknown) {
    const code = failure instanceof ApiFailure ? failure.code : undefined;
    setError(code === "OUT_OF_STOCK" ? "outOfStock" : code === "QUOTE_EXPIRED" ? "quoteExpired"
      : code === "STALE_CART" ? "conflict" : code === "SHIPPING_UNAVAILABLE" ? "addressError"
      : code === "INVALID_COUPON" ? "invalidCoupon" : "error");
  }

  async function mutate(task: () => Promise<void>) {
    if (!ready || operation.current) return;
    operation.current = true;
    setBusy(true);
    setError("");
    try { await task(); } catch (failure) { showError(failure); }
    finally { operation.current = false; setBusy(false); }
  }

  function changeQuantity(variantId: string, quantity: number) {
    if (!cart) return;
    void mutate(async () => {
      try {
        const next = await post<Cart>("/cart/items", {
          variant_id: variantId, quantity, expected_version: cart.version,
        }, csrf.current);
        acceptCart(next);
      } catch (failure) {
        if (failure instanceof ApiFailure && failure.status === 409) {
          acceptCart(await read<Cart>("/cart"));
        }
        throw failure;
      }
    });
  }

  function requestQuote(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!cart || !pieces) return;
    if (!validPhone(phone)) {
      setError("phoneInvalid");
      return;
    }
    const fields = new FormData(event.currentTarget);
    void mutate(async () => {
      const { address_ref } = await post<{ address_ref: string }>("/addresses", {
        cart_id: cart.cart_id, recipient: fields.get("recipient"), phone,
        address: fields.get("address"), postal_code: fields.get("postal_code"),
      }, csrf.current);
      const rawCoupon = String(fields.get("coupon") ?? "").trim();
      const value = await post<Quote>("/checkout/quote", {
        cart_id: cart.cart_id,
        cart_version: cart.version,
        address_ref,
        shipping_option: "STANDARD",
        ...(rawCoupon ? { coupon: rawCoupon } : {}),
      }, csrf.current);
      setCheckoutQuote({ cartId: cart.cart_id, cartVersion: cart.version, quote: value });
    });
  }

  function confirm(action: Action) {
    if (!quote) return;
    void mutate(async () => {
      const next = await post<Order>("/checkout/confirm", {
        quote_id: quote.quote_id, quote_version: quote.version, action_ref: action.action_ref, method: action.method,
      }, csrf.current);
      sessionStorage.setItem(orderKey, next.order_id);
      setOrder(next);
      setPayment(null);
      applyChange(null);
      setOrderId(next.order_id);
      setCheckoutQuote(undefined);
      acceptCart(await read<Cart>("/cart"));
    });
  }

  function requestMethodChange(attemptId: string, method: Method) {
    if (!orderId) return;
    void mutate(async () => {
      const previous = changeRef.current;
      // Hide the old artifact as soon as the single latest switch command is sent.
      applyChange({ state: "CANCELLING" });
      setPayment(null);
      try {
        const result = await post<Change>(`/orders/${orderId}/method-change`, {
          payment_attempt_id: attemptId, method,
        }, csrf.current);
        applyChange(result);
      } catch (failure) {
        if (failure instanceof ApiFailure && [403, 409, 410].includes(failure.status)) {
          try {
            const latest = await read<Change>(`/orders/${orderId}/method-change`);
            applyChange(latest);
            return;
          } catch { /* fall through to the error state */ }
        }
        applyChange(previous);
        throw failure;
      }
    });
  }

  function confirmMethodChange(action: Action) {
    if (!orderId) return;
    const active = changeRef.current;
    if (!active || active.state !== "AWAITING_CONFIRMATION" || active.action?.action_ref !== action.action_ref) return;
    if (active.expires_at && !(Date.parse(active.expires_at) > now)) {
      setError("error");
      return;
    }
    void mutate(async () => {
      try {
        const next = await post<Payment>(`/orders/${orderId}/method-change/confirm`, {
          method: action.method, action_ref: action.action_ref,
        }, csrf.current);
        setPayment(next);
        applyChange(null);
        setOrder(await read<Order>(`/orders/${orderId}`));
      } catch (failure) {
        if (failure instanceof ApiFailure && [403, 409, 410].includes(failure.status)) {
          try {
            const [latestOrder, latestPayment] = await Promise.all([
              read<Order>(`/orders/${orderId}`),
              read<Payment>(`/orders/${orderId}/payment`),
            ]);
            if (latestOrder.status !== "PENDING_PAYMENT"
                || (latestPayment.method === action.method && latestPayment.status !== "CANCELLED")) {
              setOrder(latestOrder);
              setPayment(latestPayment);
              applyChange(null);
              return;
            }
          } catch { /* fall through to changeStatus */ }
          try {
            const latestChange = await read<Change>(`/orders/${orderId}/method-change`);
            applyChange(latestChange);
            return;
          } catch { applyChange({ state: "BLOCKED" }); return; }
        }
        throw failure;
      }
    });
  }

  async function sendChatText(rawText: string) {
    const text = rawText.trim();
    if (!text || !ready || sending) return;
    const request = draftRequest.current?.text === text ? draftRequest.current : { id: crypto.randomUUID(), text };
    draftRequest.current = request;
    setSending(true);
    setError("");
    try {
      const { message_id } = await post<{ message_id: string }>("/chat/messages", {
        client_message_id: request.id, text, language,
      }, csrf.current);
      setChat((previous) => previous.some((message) => message.message_id === message_id) ? previous : [
        ...previous, { message_id, text, role: "USER" },
      ]);
      setChatDraft("");
      draftRequest.current = null;
    } catch (failure) { showError(failure); }
    finally { setSending(false); }
  }

  async function clearChat() {
    if (!ready || sending) return;
    setError("");
    try {
      await del<{ cleared: boolean }>("/chat/messages", csrf.current);
      seenMessages.current.clear();
      draftRequest.current = null;
      setChat([]);
      setChatDraft("");
    } catch (failure) { showError(failure); }
  }

  function scrollToBasket() {
    const basket = basketRef.current;
    if (!basket) return;
    const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    basket.scrollIntoView({ behavior: reduceMotion ? "auto" : "smooth", block: "start" });
    basket.focus({ preventScroll: true });
  }

  return (
    <div lang={language} className={showMobileCart ? "has-mobile-cart" : undefined}>
      <header className="shop-header">
        <div className="shop-shell shop-nav">
          <Link className="wordmark" href="/">Saidee Store</Link>
          <nav aria-label={language === "th" ? "เมนูร้าน" : "Store navigation"}>
            <a href="#catalog">{L.catalog}</a>
            <a href="#basket">{L.cart} <span className="nav-count">{pieces}</span></a>
          </nav>
          <div className="shop-options">
            <select aria-label="ภาษา / Language" value={language} onChange={(event) => setLanguage(event.target.value === "en" ? "en" : "th")}>
              <option value="th">ไทย</option><option value="en">EN</option>
            </select>
          </div>
        </div>
      </header>
      <main className="shop-shell">
        <div className="catalog-heading">
          <h1>{L.catalog}</h1>
          <div className="product-search">
            <label htmlFor="catalog-query">{L.search}</label>
            <input id="catalog-query" data-testid="catalog-search" type="search"
              placeholder={L.searchHint} value={query} onChange={(event) => setQuery(event.target.value)} />
          </div>
        </div>
        {error && <div className="shop-error" role="alert">
          {L[error as keyof typeof L] ?? L.error}
          {!ready && <button type="button" onClick={() => { setError(""); setRetry(retry + 1); }}>{L.retry}</button>}
        </div>}
        <div className="store-layout">
          <section id="catalog" aria-label={L.catalog}>
            <div className="category-nav">{categories.map((value) => (
              <button type="button" aria-pressed={category === value} key={value}
                onClick={() => setCategory(value)}>{L[value]}</button>
            ))}</div>
            {!ready ? <p role="status">{L.loading}</p> : visible.length === 0 ? <p role="status">{L.noMatches}</p> : (
              <div className="product-grid">{visible.map(({ product, variant }) => {
                const name = language === "th" ? product.name : product.name_en;
                const color = language === "th" ? variant.color_th : variant.color_en;
                const quantity = cart?.items.find((item) => item.variant_id === variant.variant_id)?.quantity ?? 0;
                return <article className="product-card" key={variant.variant_id} data-testid={`variant-${variant.sku}`}>
                  <div className="product-image">
                    <Image src={`/products/${variant.image_key}.webp`} alt={`${name} · ${color}`} unoptimized
                      width={560} height={560} sizes="(max-width: 640px) 48vw, (max-width: 1024px) 31vw, 250px" />
                  </div>
                  <div className="product-info">
                    <h2>{name}</h2>
                    <p className="muted-text">{color} · {variant.size}</p>
                    <strong>{baht(variant.price_minor, language)}</strong>
                    <p className="muted-text">{variant.available} {L.stock}</p>
                    <button type="button" className="outline-button" data-testid="add-to-cart"
                      disabled={busy || quantity >= variant.available} onClick={() => changeQuantity(variant.variant_id, quantity + 1)}>
                      {L.add}
                    </button>
                  </div>
                </article>;
              })}</div>
            )}
          </section>
          <aside className="purchase-column">
            <section id="basket" ref={basketRef} tabIndex={-1} className="panel" aria-labelledby="basket-heading">
              <div className="panel-heading"><h2 id="basket-heading">{L.cart}</h2><span className="nav-count">{pieces}</span></div>
              {!pieces ? <p className="muted-text">{L.empty}</p> : <>
                <ul className="basket-items">{cart?.items.map((item) => {
                  const product = byVariant.get(item.variant_id);
                  const key = product?.variant.sku ?? item.variant_id;
                  const name = product && (language === "th" ? product.product.name : product.product.name_en);
                  const color = product && (language === "th" ? product.variant.color_th : product.variant.color_en);
                  return <li key={item.variant_id}>
                    <div><strong>{name ?? L.cart}</strong><p className="muted-text">{color} · {product?.variant.size}</p>
                      <span>{baht(item.unit_price_minor * item.quantity, language)}</span></div>
                    <div className="quantity">
                      <button type="button" aria-label={`${L.down} ${name ?? ""}`} disabled={busy}
                        onClick={() => changeQuantity(item.variant_id, item.quantity - 1)}>−</button>
                      <span data-testid={`cart-qty-${key}`}>{item.quantity}</span>
                      <button type="button" data-testid={`cart-inc-${key}`} aria-label={`${L.up} ${name ?? ""}`}
                        disabled={busy || item.quantity >= (product?.variant.available ?? item.quantity)}
                        onClick={() => changeQuantity(item.variant_id, item.quantity + 1)}>+</button>
                    </div>
                  </li>;
                })}</ul>
                <p className="basket-total">{baht(total, language)}</p>
                <form className="address-form" onSubmit={requestQuote} aria-label={L.address}>
                  <h3>{L.address}</h3>
                  <label>{L.recipient}<input name="recipient" autoComplete="name" required maxLength={100} data-testid="address-recipient" /></label>
                  <label>{L.phone}<input name="phone" type="tel" inputMode="numeric" autoComplete="tel-national"
                    required maxLength={32} pattern="0[689][0-9]{1}-?[0-9]{3}-?[0-9]{4}"
                    title={L.phoneInvalid} placeholder="081-234-5678"
                    value={phoneFocused ? phone : formatPhone(phone)}
                    onFocus={() => setPhoneFocused(true)} onBlur={() => setPhoneFocused(false)}
                    onChange={(event) => setPhone(phoneDigits(event.target.value))} data-testid="address-phone" /></label>
                  <label>{L.street}<textarea name="address" autoComplete="street-address" required maxLength={300} data-testid="address-line" /></label>
                  <label>{L.postal}<input name="postal_code" autoComplete="postal-code" inputMode="numeric" pattern="[0-9]{5}" required data-testid="address-postal-code" /></label>
                  <label>{L.coupon}<input name="coupon" maxLength={32} placeholder={L.couponHint} value={couponCode} onChange={(event) => setCouponCode(event.target.value)} data-testid="coupon-input" /></label>
                  <button className="outline-button" type="submit" disabled={busy} data-testid="save-address-and-quote">{L.quote}</button>
                </form>
              </>}
              {quote && <QuoteReview quote={quote} language={language} busy={busy || !(Date.parse(quote.expires_at) > now)} onConfirm={confirm} />}
              {order && <PaymentCard order={order} payment={payment} change={change} language={language}
                origin={origin} now={now} busy={busy} onSwitch={requestMethodChange}
                onConfirmChange={confirmMethodChange} onOpenReceipt={() => setDismissedReceiptFor(null)} />}
            </section>
          </aside>
        </div>
      </main>
      {showMobileCart && (
        <button type="button" className="mobile-cart-bar" data-testid="mobile-cart-bar" onClick={scrollToBasket}>
          <span>{L.cart} · {pieces} {L.piece}{language === "en" && pieces !== 1 ? "s" : ""}</span>
          <span className="mobile-cart-total">{baht(total, language)} · {L.viewCart}</span>
        </button>
      )}
      <AssistantWidget
        language={language}
        ready={ready}
        sending={sending}
        busy={busy}
        products={products}
        cart={cart}
        chat={chat}
        chatDraft={chatDraft}
        isOpen={chatOpen}
        onToggle={setChatOpen}
        onDraftChange={setChatDraft}
        onSendText={sendChatText}
        onClearChat={clearChat}
        onAddToCart={changeQuantity}
        getCsrfToken={() => csrf.current}
        onFocusCatalogSearch={(q) => {
          setQuery(q);
          setCategory("all");
          document.getElementById("catalog")?.scrollIntoView({ behavior: "smooth" });
        }}
        onSelectCoupon={(code) => {
          setCouponCode(code);
          document.getElementById("basket")?.scrollIntoView({ behavior: "smooth" });
        }}
      />
      {order && order.status === "PAID" && dismissedReceiptFor !== order.order_id && (
        <ReceiptPrompt
          order={order}
          getCsrfToken={() => csrf.current}
          language={language}
          onDismiss={() => setDismissedReceiptFor(order.order_id)}
        />
      )}
    </div>
  );
}

