"use client";

import Link from "next/link";
import { useEffect, useRef, useState } from "react";
import { post } from "../../lib/checkout";

const appearance = {
  theme: "stripe", labels: "auto", inputs: "spaced",
  variables: {
    borderRadius: "4px", colorBackground: "#ffffff", colorDanger: "#df1b41",
    colorPrimary: "#0570de", colorSuccess: "#00c853", colorText: "#30313d",
    fontFamily: "default", fontSizeBase: "16px", spacingUnit: "4px",
  },
} as const;

type ConfirmEvent = object;
type CheckoutForm = {
  mount: (target: string) => void;
  destroy: () => void;
  on: (type: "confirm", callback: (event: ConfirmEvent) => void) => void;
};
type CheckoutSdk = {
  createForm: (options: { layout: "expanded" }) => CheckoutForm;
  loadActions: () => Promise<
    | { type: "success"; actions: { confirm: (options: { formConfirmEvent: ConfirmEvent }) => Promise<{ type: string }> } }
    | { type: "error" }
  >;
};
type StripeWindow = Window & {
  Stripe?: (key: string) => {
    initCheckoutFormSdk: (options: { clientSecret: Promise<string>; appearance: typeof appearance }) => CheckoutSdk;
  };
};

export default function StripeCheckoutPage() {
  const [sdkReady, setSdkReady] = useState(false);
  const [stage, setStage] = useState<"idle" | "loading" | "ready">("idle");
  const [error, setError] = useState("");
  const formRef = useRef<CheckoutForm | null>(null);
  const active = useRef(false);
  const starting = useRef(false);

  useEffect(() => {
    active.current = true;
    const stripeWindow = window as StripeWindow;
    const script = document.createElement("script");
    script.src = "https://js.stripe.com/dahlia/stripe.js";
    script.async = true;
    function onReady() {
      if (stripeWindow.Stripe) setSdkReady(true);
      else onLoadError();
    }
    function onLoadError() {
      setError("โหลด Stripe.js ไม่สำเร็จ กรุณาโหลดหน้าใหม่");
    }
    if (stripeWindow.Stripe) {
      queueMicrotask(() => { if (active.current) onReady(); });
    } else {
      script.addEventListener("load", onReady);
      script.addEventListener("error", onLoadError);
      document.head.append(script);
    }
    return () => {
      active.current = false;
      script.removeEventListener("load", onReady);
      script.removeEventListener("error", onLoadError);
      script.remove();
      formRef.current?.destroy();
      formRef.current = null;
    };
  }, []);

  async function start() {
    if (starting.current || formRef.current) return;
    starting.current = true;
    setError("");
    setStage("loading");
    try {
      const stripeFactory = (window as StripeWindow).Stripe;
      if (!stripeFactory) throw new Error();
      const session = await post<{ csrf_token: string }>("/sessions", { resume: true });
      const requestedOrder = new URL(window.location.href).searchParams.get("order");
      if (requestedOrder !== null && !/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(requestedOrder)) {
        throw new Error();
      }
      const endpoint = requestedOrder ? `/orders/${requestedOrder}/stripe-checkout` : "/stripe/checkout-sessions";
      const result = await post<{ client_secret: string; publishable_key: string }>(
        endpoint, {}, session.csrf_token,
      );
      if (!active.current) return;
      const checkout = stripeFactory(result.publishable_key).initCheckoutFormSdk({
        clientSecret: Promise.resolve(result.client_secret), appearance,
      });
      const form = checkout.createForm({ layout: "expanded" });
      formRef.current = form;
      form.mount("#checkout-form");
      const loaded = await checkout.loadActions();
      if (!active.current) return;
      if (loaded.type !== "success") throw new Error();
      let confirming = false;
      form.on("confirm", async (event) => {
        if (confirming) return;
        confirming = true;
        setError("");
        try {
          const result = await loaded.actions.confirm({ formConfirmEvent: event });
          if (result.type === "error") throw new Error();
        } catch {
          if (active.current) setError("ยืนยันรายการทดสอบไม่สำเร็จ กรุณาตรวจข้อมูลแล้วลองอีกครั้ง");
        } finally {
          confirming = false;
        }
      });
      setStage("ready");
    } catch {
      if (active.current) {
        formRef.current?.destroy();
        formRef.current = null;
        setStage("idle");
        setError("เปิดแบบฟอร์ม Stripe ไม่สำเร็จ กรุณาตรวจการตั้งค่าโหมดทดสอบหรือลองอีกครั้ง");
      }
    } finally {
      starting.current = false;
    }
  }

  return (
    <main className="checkout-page">
      <section className="panel checkout-panel" aria-labelledby="stripe-test-heading">
        <span className="test-tag">TEST · ไม่ใช่เงินจริง</span>
        <h1 id="stripe-test-heading">ทดสอบชำระเงินด้วย Stripe</h1>
        <p>ใช้บัตรทดสอบของ Stripe สำหรับรายการนี้</p>
        {stage === "idle" && (
          <button className="primary-button" type="button" disabled={!sdkReady} onClick={() => void start()}>
            เปิดแบบฟอร์มทดสอบ
          </button>
        )}
        {stage === "loading" && <p role="status">กำลังเปิดแบบฟอร์มทดสอบ</p>}
        {error && <p role="alert">{error}</p>}
        <div id="checkout-form" />
        <Link className="outline-button" href="/">กลับหน้าร้าน</Link>
      </section>
    </main>
  );
}
