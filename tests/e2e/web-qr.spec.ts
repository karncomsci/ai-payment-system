import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { minimizeAssistant, openStorefront, postAssistantMessage } from "./storefront";

function repoRoot(): string {
  let dir = process.cwd();
  while (!existsSync(path.join(dir, "compose.yaml"))) {
    const parent = path.dirname(dir);
    if (parent === dir) throw new Error(`compose.yaml not found above ${process.cwd()}`);
    dir = parent;
  }
  return dir;
}

function runHelper(script: string, ...args: string[]): string {
  return execFileSync(
    process.execPath,
    [path.join(repoRoot(), "scripts", script), ...args],
    { cwd: repoRoot(), encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] },
  ).trim();
}

async function addBlackTeeTwice(page: Page) {
  await page.getByTestId("catalog-search").fill("เสื้อดำ");
  const variantCard = page.getByTestId("variant-tee-black-m");
  await expect(variantCard).toBeVisible();
  await expect(variantCard).toContainText("100");
  await expect(variantCard).toContainText("5");

  await variantCard.getByTestId("add-to-cart").click();
  await expect(page.getByTestId("cart-qty-tee-black-m")).toHaveText("1");
  await page.getByTestId("cart-inc-tee-black-m").click();
  await expect(page.getByTestId("cart-qty-tee-black-m")).toHaveText("2");
}

async function saveBangkokAddressAndQuote(page: Page) {
  await page.getByTestId("address-recipient").fill("สมชาย ใจดี");
  await page.getByTestId("address-phone").fill("0812345678");
  await page.getByTestId("address-line").fill("123 ถนนสุขุมวิท เขตวัฒนา");
  await page.getByTestId("address-postal-code").fill("10110");
  await page.getByTestId("save-address-and-quote").click();

  await expect(page.getByTestId("quote-review")).toBeVisible();
  await expect(page.getByTestId("quote-subtotal")).toContainText("200");
  await expect(page.getByTestId("quote-discount")).toContainText("20");
  await expect(page.getByTestId("quote-shipping")).toContainText("35");
  await expect(page.getByTestId("quote-total")).toContainText("215");
  await expect(page.getByTestId("quote-tax")).toBeVisible();
  await expect(page.getByTestId("quote-expiry")).toBeVisible();
}

test.beforeEach(() => {
  // Every case starts from a fresh seeded local mock stack (quickstart).
  runHelper("reset-mock-stack.mjs");
});

test.describe("US2 · Website PromptPay QR (Q1–Q4, W2, FR-007, FR-009)", () => {
  test("selects QR without creating anything, shows only the TEST QR after confirm, and settles exactly once", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 360, height: 800 });
    await openStorefront(page);
    await expect(page.getByTestId("mock-banner")).toContainText(/TEST/);

    // Q1: search, stock, cart edit 1 -> 2, Bangkok address, 215 THB quote.
    await addBlackTeeTwice(page);
    await saveBangkokAddressAndQuote(page);

    // W2 (full): both Website methods are visible before confirming.
    await expect(page.getByTestId("method-option-LINK")).toBeVisible();
    await expect(page.getByTestId("method-option-PROMPTPAY_QR")).toBeVisible();
    await expect(page.getByTestId("confirm-method-LINK")).toBeVisible();

    // Q2: selecting PromptPay QR without confirming creates no artifact,
    // order, reservation, payment intent, or provider payment.
    await page.getByTestId("method-option-PROMPTPAY_QR").click();
    await expect(page.getByTestId("confirm-method-PROMPTPAY_QR")).toBeVisible();
    await expect(page.getByTestId("promptpay-qr")).toHaveCount(0);
    await expect(page.getByTestId("payment-checkout-link")).toHaveCount(0);
    await expect(page.getByTestId("order-id")).toHaveCount(0);

    const before = JSON.parse(runHelper("mock-stack-counts.mjs"));
    expect(before.orders).toBe(0);
    expect(before.inventory_reservations).toBe(0);
    expect(before.payment_intents).toBe(0);
    expect(before.payment_attempts).toBe(0);
    expect(before.consents).toBe(0);
    expect(before.outbox_jobs).toBe(0);
    expect(before.mock_provider_payments).toBe(0);
    expect(before.method_change_requests).toBe(0);

    // Typing "ยืนยัน" in chat still creates nothing without confirming the button.
    await postAssistantMessage(page, "ยืนยัน");
    await minimizeAssistant(page);
    const stillBefore = JSON.parse(runHelper("mock-stack-counts.mjs"));
    expect(stillBefore.orders).toBe(0);
    expect(stillBefore.inventory_reservations).toBe(0);
    expect(stillBefore.payment_intents).toBe(0);

    // Q3: confirm PromptPay QR (double click is idempotent).
    let confirmPosts = 0;
    page.on("request", (req) => {
      if (req.method() === "POST" && req.url().includes("/api/v1/checkout/confirm")) {
        confirmPosts += 1;
      }
    });
    await page.getByTestId("confirm-method-PROMPTPAY_QR").dblclick();
    const orderId = ((await page.getByTestId("order-id").textContent()) ?? "").trim();
    expect(orderId.length).toBeGreaterThan(0);
    expect(confirmPosts).toBe(1);
    await expect(page.getByTestId("order-status")).toContainText(/PENDING_PAYMENT|รอชำระ/);

    const qrCard = page.getByTestId("promptpay-card");
    await expect(qrCard).toBeVisible({ timeout: 15_000 });
    await expect(qrCard).toContainText(/TEST/);
    await expect(qrCard).toContainText(/ไม่ใช่ QR สำหรับโอนเงินจริง|not a real transfer QR/i);
    await expect(page.getByTestId("promptpay-qr")).toBeVisible();
    await expect(page.getByTestId("promptpay-ref")).toContainText(/^TEST-PROMPTPAY-/);
    await expect(page.getByTestId("promptpay-order-ref")).toContainText(orderId);
    await expect(page.getByTestId("promptpay-amount")).toContainText("215");
    await expect(page.getByTestId("promptpay-expiry")).toBeVisible();
    await expect(page.getByTestId("promptpay-instruction")).toContainText(/เครื่องเดียว|single device/i);
    await expect(page.getByTestId("order-status")).not.toContainText(/ชำระแล้ว|Paid/i);
    await expect(page.getByTestId("payment-checkout-link")).toHaveCount(0);
    await expect(page.locator('a[href*="/mock/checkout"]')).toHaveCount(0);

    // QR is visible at 360px and does not overflow horizontally.
    const layout = await page.evaluate(() => {
      const qr = document.querySelector('[data-testid="promptpay-qr"]')?.getBoundingClientRect();
      return {
        viewport: window.innerWidth,
        scrollWidth: document.documentElement.scrollWidth,
        qrLeft: qr?.left ?? -1,
        qrRight: qr?.right ?? -1,
        qrWidth: qr?.width ?? 0,
        qrHeight: qr?.height ?? 0,
      };
    });
    expect(layout.scrollWidth).toBeLessThanOrEqual(layout.viewport);
    expect(layout.qrWidth).toBeGreaterThan(100);
    expect(layout.qrHeight).toBeGreaterThan(100);
    expect(layout.qrLeft).toBeGreaterThanOrEqual(0);
    expect(layout.qrRight).toBeLessThanOrEqual(layout.viewport);

    const trace = JSON.parse(runHelper("mock-payment-trace.mjs", orderId));
    expect(trace.order_status).toBe("PENDING_PAYMENT");
    expect(trace.order_generation).toBe(1);
    expect(trace.order_amount_minor).toBe(21_500);
    expect(trace.order_count).toBe(1);
    expect(trace.intent_count).toBe(1);
    expect(trace.intent_methods).toEqual(["PROMPTPAY_QR"]);
    expect(trace.attempt_count).toBe(1);
    expect(trace.attempt_status).toBe("PENDING");
    expect(trace.attempt_details[0].artifact.qr_ref).toMatch(/^TEST-PROMPTPAY-/);
    expect(trace.outbox_create_count).toBe(1);
    expect(trace.outbox_attempts).toBe(1);
    expect(trace.provider_count).toBe(1);
    expect(trace.provider_method).toBe("PROMPTPAY_QR");
    expect(trace.provider_status).toBe("PENDING");
    expect(trace.provider_details[0].checkout_url).toBeNull();
    expect(trace.reservations).toEqual([{ state: "HELD", qty: 2 }]);

    // Q4: simulate provider success; inquiry verifies once and stock is consumed once.
    runHelper("mock-payment-outcome.mjs", orderId, "succeeded");
    await expect(page.getByTestId("order-status")).toContainText(/ชำระแล้ว|Paid/i, {
      timeout: 15_000,
    });
    await expect(page.getByTestId("promptpay-qr")).toHaveCount(0);

    const settled = JSON.parse(runHelper("mock-payment-trace.mjs", orderId));
    expect(settled.order_status).toBe("PAID");
    expect(settled.intent_count).toBe(1);
    expect(settled.intent_methods).toEqual(["PROMPTPAY_QR"]);
    expect(settled.attempt_status).toBe("SUCCEEDED");
    expect(settled.provider_count).toBe(1);
    expect(settled.provider_method).toBe("PROMPTPAY_QR");
    expect(settled.provider_status).toBe("SUCCEEDED");
    expect(settled.settlement_count).toBe(1);
    expect(settled.reservations).toEqual([{ state: "CONSUMED", qty: 2 }]);
    expect(settled.inventory_tee_black_m).toEqual({ available: 3, reserved: 0, sold: 2 });
    expect(settled.confirmation_correlation_id).toBeTruthy();
  });
});
