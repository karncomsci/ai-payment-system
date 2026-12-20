export type Language = "th" | "en";
export type Method = "LINK" | "PROMPTPAY_QR" | "STRIPE" | "STRIPE_PROMPTPAY";
export type Item = { variant_id: string; quantity: number; unit_price_minor: number };
export type Variant = {
  variant_id: string; sku: string; image_key: string; color_th: string; color_en: string;
  size: string; price_minor: number; available: number;
};
export type Product = {
  product_id: string; name: string; name_en: string; category: string; variants: Variant[];
};
export type Cart = { cart_id: string; version: number; items: Item[] };
export type Action = { method: Method; action_ref: string };
export type Quote = {
  quote_id: string; version: number; items: Item[]; subtotal_minor: number;
  discount_minor: number; shipping_minor: number; tax_minor: number; tax_policy: string;
  amount_minor: number; currency: "THB"; expires_at: string; actions: Action[];
};
export type Order = {
  order_id: string; status: string; amount_minor: number; currency: "THB"; items: Item[];
};
export type Payment = {
  order_id: string; payment_attempt_id: string; method: Method; status: string;
  mode: "mock" | "stripe_test"; amount_minor: number; currency: "THB"; expires_at?: string;
  checkout_url?: string; qr_ref?: string; verified_at?: string;
  switch_to?: "STRIPE" | "STRIPE_PROMPTPAY"; switch_until?: string;
};
export type Change = {
  state: "CANCELLING" | "AWAITING_CONFIRMATION" | "BLOCKED";
  action?: Action;
  expires_at?: string;
};
export type ChatMessage = { message_id: string; text: string; role: "USER" | "ASSISTANT" };

export class ApiFailure extends Error {
  constructor(public readonly status: number, public readonly code?: string) {
    super(code ?? `HTTP ${status}`);
  }
}

export async function read<T>(path: string, signal?: AbortSignal): Promise<T> {
  return decode<T>(await fetch(`/api/v1${path}`, { cache: "no-store", signal }));
}

export async function post<T>(path: string, data: object, csrf?: string): Promise<T> {
  return decode<T>(await fetch(`/api/v1${path}`, {
    method: "POST",
    headers: { "Content-Type": "application/json", ...(csrf ? { "X-CSRF-Token": csrf } : {}) },
    body: JSON.stringify(data),
  }));
}

export async function del<T>(path: string, csrf?: string): Promise<T> {
  return decode<T>(await fetch(`/api/v1${path}`, {
    method: "DELETE",
    headers: csrf ? { "X-CSRF-Token": csrf } : {},
  }));
}

async function decode<T>(response: Response): Promise<T> {
  if (!response.ok) {
    const data = await response.json().catch(() => null);
    throw new ApiFailure(response.status, data?.code);
  }
  return await response.json() as T;
}

export function baht(amount: number, language: Language) {
  return new Intl.NumberFormat(language === "th" ? "th-TH" : "en-TH", {
    style: "currency", currency: "THB",
  }).format(amount / 100);
}

export const PHONE_DIGITS = 10;

export function phoneDigits(raw: string): string {
  let digits = raw.replace(/\D/g, "");
  if (digits.length >= 11 && digits.startsWith("66")) digits = `0${digits.slice(2)}`;
  return digits.slice(0, PHONE_DIGITS);
}

export function formatPhone(digits: string): string {
  const value = digits.slice(0, PHONE_DIGITS);
  if (value.length <= 3) return value;
  if (value.length <= 6) return `${value.slice(0, 3)}-${value.slice(3)}`;
  return `${value.slice(0, 3)}-${value.slice(3, 6)}-${value.slice(6)}`;
}

export function validPhone(digits: string): boolean {
  return /^0[689][0-9]{8}$/.test(digits);
}

export function validCheckoutUrl(payment: Payment | null, order: Order | null, origin: string, now = Date.now()) {
  if (!payment || !order || payment.mode !== "mock" || payment.method !== "LINK"
      || order.status !== "PENDING_PAYMENT" || payment.status !== "PENDING"
      || payment.order_id !== order.order_id || payment.amount_minor !== order.amount_minor
      || payment.currency !== order.currency || !payment.checkout_url || !payment.expires_at
      || !(Date.parse(payment.expires_at) > now)) return null;
  try {
    const url = new URL(payment.checkout_url);
    if (url.protocol !== "https:" || url.origin !== origin || url.username || url.password
        || url.pathname !== "/mock/checkout" || url.hash
        || url.searchParams.get("order_id") !== order.order_id
        || !url.searchParams.get("checkout_ref")) return null;
    return url.href;
  } catch {
    return null;
  }
}

export function validMockQr(payment: Payment | null, order: Order | null, now = Date.now()) {
  if (!payment || !order || payment.mode !== "mock" || payment.method !== "PROMPTPAY_QR"
      || order.status !== "PENDING_PAYMENT" || payment.status !== "PENDING"
      || payment.order_id !== order.order_id || payment.amount_minor !== order.amount_minor
      || payment.currency !== order.currency || !payment.qr_ref
      || !payment.qr_ref.startsWith("TEST-PROMPTPAY-") || !payment.expires_at
      || !(Date.parse(payment.expires_at) > now)) return null;
  return { qrRef: payment.qr_ref, expiresAt: payment.expires_at };
}

export function otherMethod(method: Method): Method {
  return method === "LINK" ? "PROMPTPAY_QR" : "LINK";
}
